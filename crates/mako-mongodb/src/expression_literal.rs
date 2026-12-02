//! Literal parsing validates binary subtypes before constructing a constant.
use super::Expression;
use crate::{
    error::{Error, Result},
    expression_value::Value,
};
use bson::Bson;

pub(super) fn parse(value: &Bson) -> Result<Expression> {
    validate(value)?;
    Ok(Expression::Constant(Value::from_bson(value.clone())?))
}

fn validate(value: &Bson) -> Result<()> {
    match value {
        Bson::Binary(value) => {
            let subtype = u8::from(value.subtype);
            if subtype == 7 {
                return Err(Error::new(
                    9,
                    "FailedToParse",
                    "BSONColumn binary values are not allowed as expression literals",
                ));
            }
            if matches!(subtype, 3 | 5) && value.bytes.len() != 16 {
                return Err(Error::new(
                    9,
                    "FailedToParse",
                    "binary UUID and MD5 literals require exactly 16 bytes",
                ));
            }
            // The BSON decoder already checks the deprecated subtype's inner
            // length prefix before exposing its content as a Binary value.
        }
        Bson::Array(values) => {
            for value in values {
                validate(value)?;
            }
        }
        Bson::Document(document) => {
            for value in document.values() {
                validate(value)?;
            }
        }
        Bson::JavaScriptCodeWithScope(value) => {
            for value in value.scope.values() {
                validate(value)?;
            }
        }
        _ => (),
    }
    Ok(())
}
