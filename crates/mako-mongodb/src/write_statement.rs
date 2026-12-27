//! Validate every statement's wire envelope before a batch starts executing.
//! Query, update, collation and index semantics remain per-statement errors.
use super::*;

fn absent(value: &Bson) -> bool {
    matches!(value, Bson::Null | Bson::Undefined)
}

pub(super) fn wrong(path: &str, value: &Bson, expected: &str) -> Error {
    Error::new(
        14,
        "TypeMismatch",
        format!(
            "BSON field '{path}' is the wrong type '{}', expected type '{expected}'",
            command::bson_type_name(value)
        ),
    )
}

pub(super) fn object<'a>(path: &str, value: Option<&'a Bson>) -> Result<Option<&'a Document>> {
    match value {
        None | Some(Bson::Null | Bson::Undefined) => Ok(None),
        Some(Bson::Document(document)) => Ok(Some(document)),
        Some(value) => Err(wrong(path, value, "object")),
    }
}

pub(super) struct Statement<'a> {
    pub document: &'a Document,
    pub multi: bool,
    pub upsert: bool,
}

impl<'a> Statement<'a> {
    pub fn parse(document: &'a Document, update: bool, strict: bool) -> Result<Self> {
        let prefix = if update {
            "update.updates"
        } else {
            "delete.deletes"
        };
        let mut multi = false;
        let mut upsert = false;
        for (field, value) in document {
            let path = format!("{prefix}.{field}");
            match field.as_str() {
                Some("q") | Some("collation") => {
                    object(&path, Some(value))?;
                }
                Some("sort") | Some("c") if update => {
                    object(&path, Some(value))?;
                    if field == "sort" && strict {
                        return Err(Error::new(
                            323,
                            "APIStrictError",
                            format!("BSON field '{path}' is not allowed with apiStrict:true."),
                        ));
                    }
                }
                Some("hint") => {
                    Hint::parse(Some(value)).map_err(|_| {
                        Error::new(9, "FailedToParse", "Hint must be a string or an object")
                    })?;
                }
                Some("multi") | Some("upsert") if update => {
                    let flag = if absent(value) {
                        false
                    } else {
                        value.as_bool().ok_or_else(|| wrong(&path, value, "bool"))?
                    };
                    if field == "multi" {
                        multi = flag;
                    } else {
                        upsert = flag;
                    }
                }
                Some("u") if update => match value {
                    Bson::Document(_) => (),
                    Bson::Array(stages) => {
                        if stages
                            .iter()
                            .any(|stage| !matches!(stage, Bson::Document(_)))
                        {
                            return Err(Error::new(
                                14,
                                "TypeMismatch",
                                "Each element of the 'pipeline' array must be an object",
                            ));
                        }
                    }
                    _ => {
                        return Err(Error::new(
                            9,
                            "FailedToParse",
                            "Update argument must be either an object or an array",
                        ))
                    }
                },
                Some("arrayFilters") if update => {
                    if absent(value) {
                        continue;
                    }
                    let filters = value
                        .as_array()
                        .ok_or_else(|| wrong(&path, value, "array"))?;
                    for (index, filter) in filters.iter().enumerate() {
                        object(&format!("{path}.{index}"), Some(filter))?;
                    }
                }
                Some("limit") if !update => {
                    // This custom BSON parser uses numberDouble(), which reads
                    // nonnumeric BSON as zero, including explicit null.
                    let limit = crate::arithmetic::as_double(value).unwrap_or(0.0);
                    if limit != 0.0 && limit != 1.0 {
                        return Err(Error::new(
                            9,
                            "FailedToParse",
                            format!(
                                "The limit field in delete objects must be 0 or 1. Got {limit}"
                            ),
                        ));
                    }
                    multi = limit == 0.0;
                }
                _ => {
                    return Err(Error::new(
                        40415,
                        "IDLUnknownField",
                        format!("BSON field '{path}' is an unknown field."),
                    ))
                }
            }
        }
        for field in if update { ["q", "u"] } else { ["limit", "q"] } {
            if document
                .get(field)
                .is_none_or(|value| field == "q" && absent(value))
            {
                return Err(Error::new(
                    40414,
                    "IDLFailedToParse",
                    format!("BSON field '{prefix}.{field}' is missing but a required field"),
                ));
            }
        }
        Ok(Self {
            document,
            multi,
            upsert,
        })
    }
}
