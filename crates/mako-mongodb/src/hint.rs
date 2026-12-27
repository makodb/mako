//! Separate hint syntax, natural scan validation and index resolution. Missing
//! collections bypass index resolution, but still validate natural directions.
use crate::error::{Error, Result};
use crate::index_bounds::{Bounds, Endpoint, Interval};
use bson::{Bson, Document};

/// A find range constrains physical index keys. The query predicate still
/// applies to the fetched documents, independently of these endpoints.
pub(crate) struct FindRange<'a> {
    name: &'a bson::FieldName,
    bounds: Bounds,
}

impl<'a> FindRange<'a> {
    pub fn parse(command: &'a Document) -> Result<Option<Self>> {
        // Field types were checked in find_field, including for views.
        let bound = |key: &str| command.get_document(key).ok().filter(|doc| !doc.is_empty());
        let min = bound("min");
        let max = bound("max");
        let Some(first) = min.or(max) else {
            return Ok(None);
        };
        let name = first.keys().next().expect("nonempty range");
        let endpoint = |doc: &Document, inclusive| {
            let value = doc.get(name).filter(|_| doc.len() == 1).ok_or_else(|| {
                Error::bad_value("find bounds must use the same single index field")
            })?;
            if !matches!(value, Bson::Int32(_) | Bson::Int64(_)) {
                return Err(Error::unsupported("find bounds require integer keys"));
            }
            Ok(Endpoint::new(crate::ordered_key::encode(value)?, inclusive))
        };
        let mut interval = Interval::all();
        if let Some(doc) = min {
            interval.lower = endpoint(doc, true)?;
        }
        if let Some(doc) = max {
            interval.upper = endpoint(doc, false)?;
        }
        if interval.lower.key >= interval.upper.key {
            return Err(Error::bad_value("find min must be less than max"));
        }
        Ok(Some(Self {
            name,
            bounds: Bounds::range(interval.lower, interval.upper),
        }))
    }

    pub fn for_index(&self, pattern: &Document) -> Result<Bounds> {
        let direction = pattern
            .get(self.name)
            .filter(|_| pattern.len() == 1)
            .ok_or_else(|| Error::bad_value("find bounds must match the hinted index"))?;
        if crate::key::numeric_integer(direction)? != Some(1) {
            return Err(Error::unsupported("find bounds require an ascending index"));
        }
        Ok(self.bounds.clone())
    }
}

pub(crate) enum Hint {
    None,
    Natural(Document),
    Index(Bson),
    // A collection with a custom clustered name has no "_id_" index.
    MissingIdentifier,
}

#[derive(Clone, Copy)]
pub(crate) enum ScanOrder {
    Natural(bool),
    Identifier(bool),
}

impl ScanOrder {
    pub fn reverse(self) -> bool {
        match self {
            Self::Natural(reverse) | Self::Identifier(reverse) => reverse,
        }
    }

    pub fn identifier(self) -> bool {
        matches!(self, Self::Identifier(_))
    }
}

impl Hint {
    pub fn parse(value: Option<&Bson>) -> Result<Self> {
        match value {
            None => Ok(Self::None),
            Some(Bson::Document(value)) if value.is_empty() => Ok(Self::None),
            Some(Bson::Document(value)) if value.contains_key("$natural") => {
                Ok(Self::Natural(value.clone()))
            }
            Some(value @ (Bson::Document(_) | Bson::String(_))) => Ok(Self::Index(value.clone())),
            _ => Err(Error::new(
                9,
                "FailedToParse",
                "hint must be a string or an object",
            )),
        }
    }

    pub fn explicit(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn index(&self) -> bool {
        matches!(self, Self::Index(_) | Self::MissingIdentifier)
    }

    pub fn secondary(&self) -> bool {
        match self {
            Self::Index(Bson::String(name)) => name != "_id_",
            Self::Index(Bson::Document(key)) => {
                key.len() != 1 || !key.contains_key("_id") || key.get_str("_id") == Ok("hashed")
            }
            _ => false,
        }
    }

    pub fn natural_direction(&self) -> Result<Option<bool>> {
        match self {
            Self::Natural(value) => crate::sort::natural_direction(value).map_err(|_| {
                Error::bad_value("$natural hint cannot be set to a value other than -1 or 1.")
            }),
            _ => Ok(None),
        }
    }

    pub fn order(&self) -> Result<ScanOrder> {
        Ok(match self {
            Self::Index(_) => ScanOrder::Identifier(false),
            _ => ScanOrder::Natural(self.natural_direction()?.unwrap_or(false)),
        })
    }

    pub fn validate_collection(&self, exists: bool) -> Result<()> {
        if !exists {
            return Ok(());
        }
        let found = match self {
            Self::None | Self::Natural(_) => return Ok(()),
            Self::Index(Bson::String(name)) => name == "_id_",
            Self::Index(Bson::Document(pattern)) if pattern.len() == 1 => {
                pattern
                    .get("_id")
                    .map(crate::key::numeric_integer)
                    .transpose()?
                    .flatten()
                    == Some(1)
            }
            _ => false,
        };
        if found {
            Ok(())
        } else {
            Err(
                Error::bad_value("hint provided does not correspond to an existing index")
                    .planning(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn find_endpoints_use_ordered_integer_keys_with_open_outer_limits() {
        let pattern = doc! {"v": 1};
        let min = doc! {"min": {"v": -8}};
        let max = doc! {"max": {"v": 42_i64}};
        let resolve = |command| {
            FindRange::parse(command)
                .unwrap()
                .unwrap()
                .for_index(&pattern)
                .unwrap()
        };
        let lower = resolve(&min);
        let upper = resolve(&max);
        assert_eq!(lower.intervals[0].upper, Interval::all().upper);
        assert_eq!(upper.intervals[0].lower, Interval::all().lower);
        let together = resolve(&doc! {"min":{"v":-8_i64},"max":{"v":42}});
        assert_eq!(together, lower.intersect(&upper));
        assert!(together.intervals[0].lower.inclusive);
        assert!(!together.intervals[0].upper.inclusive);
        assert!(FindRange::parse(&doc! {"min": {}, "max": {}})
            .unwrap()
            .is_none());
    }

    #[test]
    fn reject_mismatched_and_unsupported_find_boundaries() {
        let command = doc! {"min":{"v":4}};
        let range = FindRange::parse(&command).unwrap().unwrap();
        for pattern in [
            doc! {"other":1},
            doc! {"v":-1},
            doc! {"v":"hashed"},
            doc! {"v":1,"other":1},
        ] {
            assert!(range.for_index(&pattern).is_err());
        }
        for command in [
            doc! {"min":{"v":1},"max":{"other":2}},
            doc! {"min":{"v":2},"max":{"v":1}},
            doc! {"min":{"v":true}},
            doc! {"max":{"v":2,"other":1}},
        ] {
            assert!(FindRange::parse(&command).is_err());
        }
    }
}
