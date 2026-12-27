//! Ordered BSON command fields. Keep raw subdocuments until each parser reaches
//! them, so duplicate checks do not erase earlier type or unknown-field errors.
use crate::{
    ddl_request::wrong_type,
    error::{Error, Result},
};
use bson::{Bson, Document, FieldName, RawDocument};
use std::{borrow::Cow, collections::HashSet};

pub(crate) struct Field<'a> {
    pub name: FieldName,
    pub value: Cow<'a, Bson>,
    raw: Option<&'a RawDocument>,
}

pub(crate) struct Fields<'a>(pub Vec<Field<'a>>);

impl<'a> Fields<'a> {
    pub fn borrowed(document: &'a Document) -> Self {
        Self(
            document
                .iter()
                .map(|(name, value)| Field {
                    name: name.clone(),
                    value: Cow::Borrowed(value),
                    raw: None,
                })
                .collect(),
        )
    }

    pub fn raw(raw: &'a RawDocument) -> Result<Self> {
        let values = crate::codec::decode_fields(raw.as_bytes())?;
        let mut fields = Vec::with_capacity(values.len());
        for ((name, value), element) in values.into_iter().zip(raw.iter_elements()) {
            let element = element.map_err(|error| Error::bad_value(error.to_string()))?;
            let nested = if element.element_type() == bson::spec::ElementType::EmbeddedDocument {
                element
                    .value()
                    .map_err(|error| Error::bad_value(error.to_string()))?
                    .as_document()
            } else {
                None
            };
            fields.push(Field {
                name,
                value: Cow::Owned(value),
                raw: nested,
            });
        }
        Ok(Self(fields))
    }
}

impl Field<'_> {
    pub fn is_null(&self) -> bool {
        matches!(*self.value, Bson::Null | Bson::Undefined)
    }

    pub fn document(&self, path: &str) -> Result<Fields<'_>> {
        match self.raw {
            Some(raw) => Fields::raw(raw),
            None => self
                .value
                .as_document()
                .map(Fields::borrowed)
                .ok_or_else(|| wrong_type(path, &self.value, "object")),
        }
    }

    pub fn check_duplicate<'a>(
        &'a self,
        seen: &mut HashSet<&'a FieldName>,
        prefix: &str,
    ) -> Result<()> {
        if !seen.insert(&self.name) {
            let mut message = format!("BSON field '{prefix}.").into_bytes();
            message.extend_from_slice(self.name.as_bytes());
            message.extend_from_slice(b"' is a duplicate field");
            return Err(Error::from_bytes(40413, "IDLDuplicateField", message));
        }
        Ok(())
    }
}
