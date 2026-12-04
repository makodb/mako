//! Borrowed views let query predicates read BSON and shared pipeline values
//! through the same walkers, without expanding intermediate containers.
use crate::error::Result;
use crate::expression_value::{Data, Value};
use bson::{Bson, Document};
use std::cmp::Ordering;

#[derive(Clone, Copy)]
pub(crate) enum ValueView<'a> {
    Bson(&'a Bson),
    Shared(&'a Value),
}

#[derive(Clone, Copy)]
pub(crate) enum ArrayView<'a> {
    Bson(&'a [Bson]),
    Shared(&'a [Value], bool),
}

#[derive(Clone, Copy)]
pub(crate) enum DocumentView<'a> {
    Bson(&'a Document),
    Shared(&'a Value),
    Indexed(ArrayView<'a>),
}

impl<'a> From<&'a Document> for DocumentView<'a> {
    fn from(value: &'a Document) -> Self {
        Self::Bson(value)
    }
}

impl<'a> From<&'a Value> for DocumentView<'a> {
    fn from(value: &'a Value) -> Self {
        Self::Shared(value)
    }
}

impl<'a> DocumentView<'a> {
    pub fn get(self, name: impl AsRef<[u8]>) -> Option<ValueView<'a>> {
        let name = name.as_ref();
        match self {
            Self::Bson(document) => document.get(name).map(ValueView::Bson),
            Self::Shared(document) => document.get(name).map(ValueView::Shared),
            Self::Indexed(values) => std::str::from_utf8(name)
                .ok()
                .and_then(|name| name.parse::<usize>().ok())
                .filter(|index| index.to_string().as_bytes() == name)
                .and_then(|index| values.get(index)),
        }
    }

    pub fn to_value(self) -> Result<Value> {
        match self {
            Self::Bson(document) => Value::from_document(document.clone()),
            Self::Shared(value) => Ok(value.without_missing_slots()),
            Self::Indexed(values) => Ok(Value::object(
                values
                    .iter()
                    .enumerate()
                    .map(|(index, value)| Ok((index.to_string().into(), value.to_value()?)))
                    .collect::<Result<_>>()?,
            )),
        }
    }
}

impl<'a> ArrayView<'a> {
    pub fn len(self) -> usize {
        match self {
            Self::Bson(values) => values.len(),
            Self::Shared(values, false) => values.len(),
            Self::Shared(values, true) => values.iter().filter(|value| !value.is_missing()).count(),
        }
    }

    pub fn get(self, index: usize) -> Option<ValueView<'a>> {
        match self {
            Self::Bson(values) => values.get(index).map(ValueView::Bson),
            Self::Shared(values, false) => values.get(index).map(ValueView::Shared),
            Self::Shared(values, true) => values
                .iter()
                .filter(|value| !value.is_missing())
                .nth(index)
                .map(ValueView::Shared),
        }
    }

    pub fn iter(self) -> impl Iterator<Item = ValueView<'a>> {
        let (bson, shared, compact) = match self {
            Self::Bson(values) => (values, &[][..], false),
            Self::Shared(values, compact) => (&[][..], values, compact),
        };
        bson.iter().map(ValueView::Bson).chain(
            shared
                .iter()
                .filter(move |value| !compact || !value.is_missing())
                .map(ValueView::Shared),
        )
    }
}

impl<'a> ValueView<'a> {
    pub fn scalar(self) -> Option<&'a Bson> {
        match self {
            Self::Bson(Bson::Array(_) | Bson::Document(_)) => None,
            Self::Bson(value) => Some(value),
            Self::Shared(value) => value.scalar(),
        }
    }

    pub fn array(self) -> Option<ArrayView<'a>> {
        match self {
            Self::Bson(Bson::Array(values)) => Some(ArrayView::Bson(values)),
            Self::Shared(value) => match value.data() {
                Data::Array(values) => Some(ArrayView::Shared(values, value.has_missing_slots())),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn document(self) -> Option<DocumentView<'a>> {
        match self {
            Self::Bson(Bson::Document(document)) => Some(DocumentView::Bson(document)),
            Self::Shared(value) if value.fields().is_some() => Some(DocumentView::Shared(value)),
            _ => None,
        }
    }

    pub fn type_code(self) -> u8 {
        match self {
            Self::Bson(value) => value.element_type() as u8,
            Self::Shared(value) => match value.data() {
                Data::Missing => 0,
                Data::Scalar(value) => value.element_type() as u8,
                Data::Object { .. } => 3,
                Data::Array(_) => 4,
            },
        }
    }

    pub fn rank(self) -> i32 {
        match self {
            Self::Bson(value) => crate::compare::rank(value),
            Self::Shared(value) => match value.data() {
                Data::Missing => 0,
                Data::Scalar(value) => crate::compare::rank(value),
                Data::Object { .. } => 20,
                Data::Array(_) => 25,
            },
        }
    }

    pub fn to_value(self) -> Result<Value> {
        match self {
            Self::Bson(value) => Value::from_bson(value.clone()),
            Self::Shared(value) => Ok(value.without_missing_slots()),
        }
    }

    /// A query operand is a bounded BSON tree. Visiting that tree bounds
    /// comparison work even when the input contains repeated shared subtrees.
    pub fn compare_bson(self, other: &Bson) -> Result<Ordering> {
        let order = self.rank().cmp(&crate::compare::rank(other));
        if order != Ordering::Equal {
            return Ok(order);
        }
        let value = match self {
            Self::Shared(value) => value,
            Self::Bson(value) => return crate::compare::compare(value, other),
        };
        match value.data() {
            Data::Missing => Ok(Ordering::Equal),
            Data::Scalar(value) => crate::compare::compare(value, other),
            Data::Array(values) => {
                let Bson::Array(other) = other else {
                    unreachable!()
                };
                for (value, other) in values.iter().filter(|value| !value.is_missing()).zip(other) {
                    let order = Self::Shared(value).compare_bson(other)?;
                    if order != Ordering::Equal {
                        return Ok(order);
                    }
                }
                Ok(values
                    .iter()
                    .filter(|value| !value.is_missing())
                    .count()
                    .cmp(&other.len()))
            }
            Data::Object { fields, .. } => {
                let Bson::Document(other) = other else {
                    unreachable!()
                };
                for ((name, value), (other_name, other)) in fields.iter().zip(other) {
                    let value = Self::Shared(value);
                    let order = value
                        .rank()
                        .cmp(&crate::compare::rank(other))
                        .then_with(|| name.cmp(other_name));
                    if order != Ordering::Equal {
                        return Ok(order);
                    }
                    let order = value.compare_bson(other)?;
                    if order != Ordering::Equal {
                        return Ok(order);
                    }
                }
                Ok(fields.len().cmp(&other.len()))
            }
        }
    }
}
