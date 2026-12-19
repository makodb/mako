//! Separate hint syntax, natural scan validation and index resolution. Missing
//! collections bypass index resolution, but still validate natural directions.
use crate::error::{Error, Result};
use bson::{Bson, Document};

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
