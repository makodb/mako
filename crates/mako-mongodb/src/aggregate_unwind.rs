//! Expand one array element at a time, retaining shared input between batches.
use crate::{
    error::{Error, Result},
    expression::{field_path, Dependencies},
    expression_value::{Data, Value},
};
use bson::Bson;

pub(super) struct Unwind {
    path: Vec<bson::FieldName>,
    index_path: Option<Vec<bson::FieldName>>,
    preserve: bool,
    smallest_limit: Option<u64>,
    pending: Option<Pending>,
}

struct Pending {
    input: Value,
    position: usize,
}

impl Unwind {
    pub fn parse(operand: &Bson) -> Result<Self> {
        let mut path = b"".as_slice();
        let mut index_path = None;
        let mut preserve = false;
        match operand {
            value if value.as_string_bytes().is_some() => path = value.as_string_bytes().unwrap(),
            Bson::Document(options) => {
                for (name, value) in options {
                    match name.as_str() {
                        Some("path") => {
                            path = value.as_string_bytes().ok_or_else(|| {
                                Error::new(28808, "Location28808", "$unwind path must be a string")
                            })?;
                        }
                        Some("preserveNullAndEmptyArrays") => {
                            preserve = value.as_bool().ok_or_else(|| {
                                Error::new(
                                    28809,
                                    "Location28809",
                                    "$unwind preservation must be boolean",
                                )
                            })?;
                        }
                        Some("includeArrayIndex") => {
                            let name = value
                                .as_string_bytes()
                                .filter(|value| !value.is_empty())
                                .ok_or_else(|| {
                                    Error::new(
                                        28810,
                                        "Location28810",
                                        "$unwind index needs a nonempty string",
                                    )
                                })?;
                            if name.starts_with(b"$") {
                                return Err(Error::new(
                                    28822,
                                    "Location28822",
                                    "$unwind index must not start with '$'",
                                ));
                            }
                            index_path = Some(name);
                        }
                        _ => {
                            return Err(Error::new(
                                28811,
                                "Location28811",
                                "unknown $unwind option",
                            ))
                        }
                    }
                }
            }
            _ => {
                return Err(Error::new(
                    15981,
                    "Location15981",
                    format!("expected either a string or an object as specification for $unwind stage, got {}",crate::command::bson_type_name(operand)),
                ))
            }
        }
        if path.is_empty() {
            return Err(Error::new(
                28812,
                "Location28812",
                "$unwind requires a path",
            ));
        }
        let path = path.strip_prefix(b"$").ok_or_else(|| {
            Error::from_bytes(
                28818,
                "Location28818",
                [
                    b"path option to $unwind stage should be prefixed with a '$': ".as_slice(),
                    path,
                ]
                .concat(),
            )
        })?;
        if path.contains(&0) {
            return Err(Error::new(
                16419,
                "Location16419",
                "$unwind path must not contain NUL",
            ));
        }
        Ok(Self {
            path: field_path(path)?,
            index_path: index_path.map(field_path).transpose()?,
            preserve,
            smallest_limit: None,
            pending: None,
        })
    }

    pub fn dependencies(&self, dependencies: &mut Dependencies) {
        dependencies.insert(&self.path);
    }

    pub fn path(&self) -> &[bson::FieldName] {
        &self.path
    }

    pub fn input_path(&self, path: &[bson::FieldName]) -> Option<Vec<bson::FieldName>> {
        let intersects =
            |modified: &[bson::FieldName]| path.starts_with(modified) || modified.starts_with(path);
        (!intersects(&self.path)
            && !self
                .index_path
                .as_ref()
                .is_some_and(|index| intersects(index)))
        .then(|| path.to_vec())
    }

    pub fn preserves(&self) -> bool {
        self.preserve
    }

    pub(super) fn explain(&self) -> bson::Document {
        use bson::FieldPath;
        let mut path = b"$".to_vec();
        path.extend_from_slice(self.path.join_names(".").as_bytes());
        let path =
            String::from_utf8(path).map_or_else(|e| Bson::RawString(e.into_bytes()), Bson::String);
        let mut spec = bson::doc! {"path":path};
        if self.preserve {
            spec.insert("preserveNullAndEmptyArrays", true);
        }
        if let Some(index) = &self.index_path {
            let name = index.join_names(".");
            spec.insert(
                "includeArrayIndex",
                name.as_str()
                    .map_or_else(|| Bson::RawString(name.as_bytes().to_owned()), Bson::from),
            );
        }
        bson::doc! {"$unwind":spec}
    }

    pub fn can_absorb_match(&self) -> bool {
        !self.preserve && self.index_path.is_none()
    }

    pub fn push_limit(&mut self, count: u64) -> bool {
        if self.preserve && self.smallest_limit.is_none_or(|old| count < old) {
            self.smallest_limit = Some(count);
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub fn retained_bytes(&self) -> usize {
        self.pending
            .as_ref()
            .map_or(0, |pending| pending.input.memory())
    }

    pub fn clear(&mut self) {
        self.pending = None;
    }

    pub fn start(&mut self, input: Value) -> Result<Option<Value>> {
        check_runtime_path(&self.path)?;
        self.pending = Some(Pending { input, position: 0 });
        self.next()
    }

    pub fn start_joined(&mut self, input: Value, position: i64) -> Result<Option<Value>> {
        let mut output = self.start(input)?;
        if let (Some(output), Some(path)) = (&mut output, &self.index_path) {
            *output = write(output, path, Some(Value::from_bson(Bson::Int64(position))?));
        }
        Ok(output)
    }

    pub fn next(&mut self) -> Result<Option<Value>> {
        crate::session_cache::check_interrupt()?;
        let Some(mut pending) = self.pending.take() else {
            return Ok(None);
        };
        let selected = lookup(&pending.input, &self.path);
        let mut index = None;
        let mut output = match selected.map(Value::data) {
            Some(Data::Array(values)) if values.is_empty() => {
                if !self.preserve {
                    return Ok(None);
                }
                // An index written into the removed field restores its original
                // field position on the reference, including nested index paths.
                if self.index_path.as_ref().is_some_and(|index| {
                    index.starts_with(&self.path) || self.path.starts_with(index)
                }) {
                    pending.input.clone()
                } else {
                    write(&pending.input, &self.path, None)
                }
            }
            Some(Data::Array(values)) => {
                index = Some(pending.position as i64);
                let output = if self
                    .index_path
                    .as_ref()
                    .is_some_and(|index| self.path.starts_with(index))
                {
                    pending.input.clone()
                } else {
                    write(
                        &pending.input,
                        &self.path,
                        Some(values[pending.position].clone()),
                    )
                };
                pending.position += 1;
                if pending.position < values.len() {
                    self.pending = Some(pending);
                }
                output
            }
            _ if selected.is_none_or(Value::is_nullish) && !self.preserve => return Ok(None),
            _ => pending.input,
        };
        if let Some(path) = &self.index_path {
            check_runtime_path(path)?;
            let value = index.map_or_else(Value::null, |index| {
                Value::from_bson(Bson::Int64(index)).unwrap()
            });
            output = write(&output, path, Some(value));
        }
        Ok(Some(output))
    }
}

fn check_runtime_path(path: &[bson::FieldName]) -> Result<()> {
    if path.len() >= 200 {
        Err(Error::new(
            5984700,
            "Location5984700",
            "nested document path exceeds runtime depth",
        ))
    } else {
        Ok(())
    }
}

fn lookup<'a>(mut value: &'a Value, path: &[bson::FieldName]) -> Option<&'a Value> {
    for name in path {
        value = value.get(name)?;
    }
    Some(value)
}

// Unwind and index paths address object fields. Intermediate arrays and scalars
// become objects when writing an index; they do not fan out like projections.
fn write(input: &Value, path: &[bson::FieldName], replacement: Option<Value>) -> Value {
    let mut fields = input.fields().unwrap_or(&[]).to_vec();
    let position = fields.iter().position(|(name, _)| name == &path[0]);
    let replacement = if path.len() == 1 {
        replacement
    } else {
        let empty = Value::object(Vec::new());
        let child = position.map_or(&empty, |position| &fields[position].1);
        Some(write(child, &path[1..], replacement))
    };
    match (position, replacement) {
        (Some(position), Some(value)) => fields[position].1 = value,
        (Some(position), None) => {
            fields.remove(position);
        }
        (None, Some(value)) => fields.push((path[0].clone(), value)),
        (None, None) => (),
    }
    Value::object(fields).with_metadata(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn expansion_retains_one_shared_input_and_releases_it_on_disposal() {
        let element = Value::from_bson(Bson::Int32(1)).unwrap();
        let payload = Value::from_bson(Bson::String("x".repeat(1024 * 1024))).unwrap();
        let input = Value::object(vec![
            ("a".into(), Value::array(vec![element; 100_000])),
            ("payload".into(), payload.clone()),
        ]);
        let mut unwind = Unwind::parse(&Bson::Document(
            doc! { "path": "$a", "includeArrayIndex": "i" },
        ))
        .unwrap();
        let first = unwind.start(input.clone()).unwrap().unwrap();
        let retained = unwind.retained_bytes();
        assert_eq!(retained, input.memory());
        assert_eq!(first.get("payload").unwrap().identity(), payload.identity());
        for index in 1..1000 {
            let output = unwind.next().unwrap().unwrap();
            assert_eq!(output.get("i").unwrap().scalar(), Some(&Bson::Int64(index)));
            assert_eq!(
                output.get("payload").unwrap().identity(),
                payload.identity()
            );
            assert_eq!(unwind.retained_bytes(), retained);
        }
        unwind.clear();
        assert_eq!(unwind.retained_bytes(), 0);
        assert!(unwind.next().unwrap().is_none());
    }
}
