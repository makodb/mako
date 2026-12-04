//! Last-value field replacement preserves each field's first insertion position.
use crate::{
    error::{Error, Result},
    expression_value::{Data, Value},
};
use std::collections::HashMap;

#[derive(Default)]
pub(crate) struct ObjectMerge {
    fields: Vec<(bson::FieldName, Value)>,
    index: HashMap<bson::FieldName, usize>,
    bytes: usize,
}

impl ObjectMerge {
    pub fn add(&mut self, value: Option<&Value>, classic: bool) -> Result<()> {
        let Some(value) = value.filter(|value| !value.is_nullish()) else {
            return Ok(());
        };
        let Data::Object { fields, .. } = value.data() else {
            return Err(if classic {
                Error::new(
                    40400,
                    "Location40400",
                    "$mergeObjects requires object inputs",
                )
            } else {
                Error::new(
                    5911200,
                    "Location5911200",
                    "$mergeObjects requires object inputs",
                )
            });
        };
        for (name, value) in fields {
            if let Some(position) = self.index.get(name) {
                self.bytes = self
                    .bytes
                    .saturating_sub(self.fields[*position].1.memory())
                    .saturating_add(value.memory());
                self.fields[*position].1 = value.clone();
            } else {
                self.index.insert(name.clone(), self.fields.len());
                self.bytes = self
                    .bytes
                    .saturating_add(name.len())
                    .saturating_add(value.memory());
                self.fields.push((name.clone(), value.clone()));
            }
        }
        Ok(())
    }

    pub fn memory(&self) -> usize {
        self.bytes
    }

    pub fn partial(&self) -> Value {
        Value::object(self.fields.clone())
    }

    pub fn value(self) -> Value {
        Value::object(self.fields)
    }
}
