//! Capped storage options shared by create, collMod and catalog reopen.
use crate::{
    ddl_request::wrong_types,
    error::{Error, Result},
    index_modify::invalid,
};
use bson::{Bson, Document, FieldName};

pub(crate) const MAX_SIZE: i64 = 1 << 50;
pub(crate) const INDEX_NOTE: &str =
    "The autoIndexId option is deprecated and will be removed in a future release";

#[derive(Clone, Default)]
pub(crate) struct Options {
    pub enabled: Option<bool>,
    pub size: Option<i64>,
    pub max: Option<i32>,
    pub auto_index: Option<bool>,
}

pub(crate) fn number(n: i64) -> Bson {
    i32::try_from(n).map(Bson::Int32).unwrap_or(Bson::Int64(n))
}

fn range(key: &str, limit: &str, n: i64) -> Error {
    Error::bad_value(format!(
        "BSON field '{key}' value must be {limit}, actual value '{n}'"
    ))
}

impl Options {
    pub fn field(
        &mut self,
        name: &FieldName,
        value: &Bson,
        command: &str,
        strict: bool,
    ) -> Result<bool> {
        let Some(key) = name.as_str() else {
            return Ok(false);
        };
        if !matches!(
            (command, key),
            ("create", "size" | "max" | "capped" | "autoIndexId")
                | ("collMod", "cappedSize" | "cappedMax")
        ) {
            return Ok(false);
        }
        if matches!(value, Bson::Null | Bson::Undefined) {
            return Ok(true);
        }
        let path = format!("{command}.{key}");
        let check_api = || {
            if strict && command == "create" && key != "capped" {
                return Err(Error::new(
                    323,
                    "APIStrictError",
                    format!("BSON field '{path}' is not allowed with apiStrict:true."),
                ));
            }
            Ok(())
        };
        if matches!(key, "capped" | "autoIndexId") {
            let flag =
                crate::write_concern::safe_bool(&path, value, "double, int, bool, decimal, long")?;
            check_api()?;
            if key == "capped" {
                self.enabled = flag;
            } else {
                self.auto_index = flag;
            }
        } else {
            let allowed = if command == "create" {
                "double, long, int, decimal"
            } else {
                "int, decimal, double, long"
            };
            let n = crate::key::numeric_i64(value)?
                .ok_or_else(|| wrong_types(&path, value, allowed))?;
            check_api()?;
            if matches!(key, "size" | "cappedSize") {
                if n < 1 {
                    return Err(range(key, ">= 1", n));
                }
                if n > MAX_SIZE {
                    return Err(range(key, "<= 1125899906842624", n));
                }
                self.size = Some(n);
            } else {
                if n > i64::from(i32::MAX) {
                    return Err(range(key, "< 2147483648", n));
                }
                self.max = Some(if n <= 0 { i32::MAX } else { n as i32 });
            }
        }
        Ok(true)
    }

    pub fn first(&self) -> Option<&'static str> {
        if self.size.is_some() {
            Some("cappedSize")
        } else {
            self.max.map(|_| "cappedMax")
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.enabled == Some(true) {
            if self.size.is_none() {
                return Err(invalid(
                    "the 'size' field is required when 'capped' is true",
                ));
            }
        } else if self.first().is_some() {
            return Err(invalid("the 'capped' field needs to be true when either the 'size' or 'max' fields are present"));
        }
        Ok(())
    }

    pub fn write(&self, options: &mut Document) {
        if self.enabled == Some(true) {
            options.insert("capped", true);
        }
        if let Some(size) = self.size {
            options.insert("size", number(size));
        }
        if let Some(max) = self.max {
            options.insert("max", max);
        }
        if let Some(index) = self.auto_index {
            options.insert("autoIndexId", index);
        }
    }
}
