//! Array mutations and their value-level semantics. Path creation and immutable
//! fields are handled by the document updater.
use crate::{
    collation,
    compare::compare,
    error::{Error, Result},
    key::numeric_integer,
    query::PullMatcher,
};
use bson::{Bson, Document};
use std::{cmp::Ordering, collections::BTreeSet};

fn equality_key(value: &Bson) -> Result<Vec<u8>> {
    if collation::simple() {
        crate::key::encode_id(value)
    } else {
        crate::key::encode_id(&collation::comparison_value(value)?)
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Effects {
    // Byte changes are detected by the document updater. Some array operations
    // also require a write or field validation when their bytes do not change.
    pub force_write: bool,
    pub force_validation: bool,
}

impl Effects {
    pub fn forced(write: bool) -> Self {
        Self {
            force_write: write,
            force_validation: write,
        }
    }
}

pub(crate) enum ArrayUpdate {
    Push(Push),
    AddToSet(Vec<(Bson, Vec<u8>)>),
    Pop(bool),
    Pull(PullMatcher),
    PullAll(BTreeSet<Vec<u8>>),
}

impl ArrayUpdate {
    pub fn parse(operator: &str, value: &Bson) -> Result<Self> {
        Ok(match operator {
            "$push" => Self::Push(Push::parse(value)?),
            "$addToSet" => {
                let values = match value {
                    Bson::Document(document)
                        if document.keys().next().is_some_and(|key| key == "$each") =>
                    {
                        let values = document.get_array("$each").map_err(|_| {
                            Error::new(14, "TypeMismatch", "$each must be an array")
                        })?;
                        if document.len() != 1 {
                            return Err(Error::bad_value("unexpected fields after $each"));
                        }
                        values.as_slice()
                    }
                    value => std::slice::from_ref(value),
                };
                let mut seen = BTreeSet::new();
                let mut distinct = Vec::new();
                for value in values {
                    let key = equality_key(value)?;
                    if seen.insert(key.clone()) {
                        distinct.push((value.clone(), key));
                    }
                }
                Self::AddToSet(distinct)
            }
            "$pop" => {
                let direction = numeric_integer(value)?;
                if !matches!(direction, Some(-1 | 1)) {
                    return Err(Error::new(9, "FailedToParse", "$pop requires 1 or -1"));
                }
                Self::Pop(direction == Some(-1))
            }
            "$pull" => Self::Pull(PullMatcher::parse(value)?),
            "$pullAll" => Self::PullAll(
                value
                    .as_array()
                    .ok_or_else(|| Error::bad_value("$pullAll needs an array"))?
                    .iter()
                    .map(equality_key)
                    .collect::<Result<_>>()?,
            ),
            _ => unreachable!("array update operator"),
        })
    }

    pub fn removes(&self) -> bool {
        matches!(self, Self::Pop(_) | Self::Pull(_) | Self::PullAll(_))
    }

    pub(crate) fn logs_append(&self, len: usize) -> bool {
        match self {
            Self::AddToSet(_) => true,
            Self::Push(p) => {
                len != 0
                    && p.sort.is_none()
                    && p.position.is_none_or(|n| n > len as i64)
                    && p.slice
                        .is_none_or(|n| n.unsigned_abs() >= (len + p.values.len()) as u64)
            }
            _ => false,
        }
    }

    pub fn apply(&self, previous: Option<&Bson>) -> Result<(Option<Bson>, Effects)> {
        let existing = match previous {
            Some(Bson::Array(values)) => values.as_slice(),
            None if self.removes() => return Ok((None, Effects::default())),
            None => &[],
            _ if matches!(self, Self::Pop(_)) => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    "$pop requires an array field",
                ))
            }
            _ => return Err(Error::bad_value("array update requires an array field")),
        };
        let mut effects = Effects::default();
        let values = match self {
            Self::Push(push) => {
                let (values, changed) = push.apply(existing)?;
                effects = changed;
                values
            }
            Self::AddToSet(values) => {
                // Only retain the operand's keys. Large existing arrays need
                // one temporary equality key at a time, not a second full set.
                let mut absent = values
                    .iter()
                    .map(|(_, key)| key.as_slice())
                    .collect::<BTreeSet<_>>();
                for value in existing {
                    if absent.is_empty() {
                        break;
                    }
                    absent.remove(equality_key(value)?.as_slice());
                }
                let mut output = existing.to_vec();
                output.extend(
                    values
                        .iter()
                        .filter(|(_, key)| absent.contains(key.as_slice()))
                        .map(|(value, _)| value.clone()),
                );
                output
            }
            Self::Pop(front) => {
                if existing.is_empty() {
                    Vec::new()
                } else if *front {
                    existing[1..].to_vec()
                } else {
                    existing[..existing.len() - 1].to_vec()
                }
            }
            Self::Pull(_) | Self::PullAll(_) => {
                let mut output = Vec::with_capacity(existing.len());
                for value in existing {
                    let remove = match self {
                        Self::Pull(matcher) => matcher.matches(value)?,
                        Self::PullAll(keys) => keys.contains(&equality_key(value)?),
                        _ => unreachable!(),
                    };
                    if !remove {
                        output.push(value.clone());
                    }
                }
                output
            }
        };
        Ok((Some(Bson::Array(values)), effects))
    }
}

pub(crate) struct Push {
    values: Vec<Bson>,
    position: Option<i64>,
    slice: Option<i64>,
    sort: Option<ArraySort>,
}

impl Push {
    fn parse(value: &Bson) -> Result<Self> {
        let mut push = Self {
            values: Vec::new(),
            position: None,
            slice: None,
            sort: None,
        };
        if let Bson::Document(document) = value {
            if let Some(each) = document.get("$each") {
                if document.keys().any(|key| {
                    !matches!(
                        key.as_str(),
                        Some("$each") | Some("$position") | Some("$slice") | Some("$sort")
                    )
                }) {
                    return Err(Error::bad_value("unknown $push modifier"));
                }
                push.values = each
                    .as_array()
                    .ok_or_else(|| Error::bad_value("$each needs an array"))?
                    .clone();
                push.slice = document.get("$slice").map(integer_modifier).transpose()?;
                push.sort = document.get("$sort").map(ArraySort::parse).transpose()?;
                push.position = document
                    .get("$position")
                    .map(integer_modifier)
                    .transpose()?;
                return Ok(push);
            }
        }
        push.values.push(value.clone());
        Ok(push)
    }

    fn apply(&self, existing: &[Bson]) -> Result<(Vec<Bson>, Effects)> {
        let position = match self.position {
            Some(value) if value < 0 => existing
                .len()
                .saturating_sub(usize::try_from(value.unsigned_abs()).unwrap_or(usize::MAX)),
            Some(value) => existing
                .len()
                .min(usize::try_from(value).unwrap_or(usize::MAX)),
            None => existing.len(),
        };
        let mut values = Vec::with_capacity(existing.len() + self.values.len());
        values.extend_from_slice(&existing[..position]);
        values.extend_from_slice(&self.values);
        values.extend_from_slice(&existing[position..]);
        let effects = Effects {
            force_write: !self.values.is_empty() || (self.sort.is_some() && !existing.is_empty()),
            force_validation: !self.values.is_empty() || self.sort.is_some(),
        };
        if let Some(sort) = &self.sort {
            sort.apply(&mut values)?;
        }
        if let Some(slice) = self.slice {
            let retained = values
                .len()
                .min(usize::try_from(slice.unsigned_abs()).unwrap_or(usize::MAX));
            if slice < 0 {
                values.drain(..values.len() - retained);
            } else {
                values.truncate(retained);
            }
        }
        Ok((values, effects))
    }
}

fn integer_modifier(value: &Bson) -> Result<i64> {
    numeric_integer(value)?.ok_or_else(|| Error::bad_value("array modifier needs an integral i64"))
}

enum ArraySort {
    Value(bool),
    Fields(Vec<(bson::FieldName, bool)>),
}

impl ArraySort {
    fn parse(value: &Bson) -> Result<Self> {
        if let Bson::Document(document) = value {
            if document.is_empty() {
                return Err(Error::bad_value("array sort cannot be empty"));
            }
            let mut fields = Vec::new();
            for (path, value) in document {
                let ascending = sort_direction(value)?;
                if path.split('.').any(|part| part.is_empty()) {
                    return Err(Error::bad_value("array sort path has an empty component"));
                }
                fields.push((path.clone(), ascending));
            }
            Ok(Self::Fields(fields))
        } else {
            Ok(Self::Value(sort_direction(value)?))
        }
    }

    fn apply(&self, values: &mut [Bson]) -> Result<()> {
        let mut failure = None;
        // Equal sort keys have no specified order in MongoDB. Use a stable
        // order here; tests with ties check valid ordering and membership.
        values.sort_by(|left, right| match self.compare(left, right) {
            Ok(order) => order,
            Err(error) => {
                failure = Some(error);
                Ordering::Equal
            }
        });
        failure.map_or(Ok(()), Err)
    }

    fn compare(&self, left: &Bson, right: &Bson) -> Result<Ordering> {
        match self {
            Self::Value(ascending) => directed(left, right, *ascending),
            Self::Fields(fields) => {
                for (path, ascending) in fields {
                    let order = directed(sort_key(left, path), sort_key(right, path), *ascending)?;
                    if order != Ordering::Equal {
                        return Ok(order);
                    }
                }
                Ok(Ordering::Equal)
            }
        }
    }
}

fn sort_direction(value: &Bson) -> Result<bool> {
    let value = match value {
        Bson::Int32(value) => f64::from(*value),
        Bson::Int64(value) => *value as f64,
        Bson::Double(value) => *value,
        Bson::Decimal128(value) => value.to_string().parse::<f64>().unwrap_or(f64::NAN),
        _ => f64::NAN,
    };
    if value == 1.0 {
        Ok(true)
    } else if value == -1.0 {
        Ok(false)
    } else {
        Err(Error::bad_value("array sort direction must be 1 or -1"))
    }
}

fn directed(left: &Bson, right: &Bson, ascending: bool) -> Result<Ordering> {
    let order = compare(left, right)?;
    Ok(if ascending { order } else { order.reverse() })
}

fn sort_key(value: &Bson, path: impl AsRef<[u8]>) -> &Bson {
    let path = path.as_ref();
    match value {
        Bson::Document(document) => sort_field(document, path).unwrap_or(&Bson::Null),
        _ => &Bson::Null,
    }
}

fn sort_field(document: &Document, path: impl AsRef<[u8]>) -> Option<&Bson> {
    let path = path.as_ref();
    if let Some(value) = document.get(path) {
        return Some(value);
    }
    let (first, rest) = split_path(path)?;
    sort_child(document.get(first)?, rest)
}

fn sort_child(value: &Bson, path: impl AsRef<[u8]>) -> Option<&Bson> {
    let path = path.as_ref();
    match value {
        Bson::Document(document) => sort_field(document, path),
        Bson::Array(values) => {
            let (part, rest) =
                split_path(path).map_or((path, None), |(part, rest)| (part, Some(rest)));
            let index = std::str::from_utf8(part).ok()?.parse::<usize>().ok()?;
            if part != index.to_string().as_bytes() {
                return None;
            }
            let value = values.get(index)?;
            rest.map_or(Some(value), |rest| sort_child(value, rest))
        }
        _ => None,
    }
}

fn split_path(path: &[u8]) -> Option<(&[u8], &[u8])> {
    let index = path.iter().position(|byte| *byte == b'.')?;
    Some((&path[..index], &path[index + 1..]))
}
