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
        Bson::RawLegacy(value) => {
            match value.as_ref() {
                bson::RawLegacy::BinaryOld(_) => return Err(Error::new(
                    9,
                    "FailedToParse",
                    "BinData subtype ByteArrayDeprecated (2) requires a valid inner length prefix",
                )),
                bson::RawLegacy::JavaScriptCodeWithScope { scope, .. } => {
                    for value in scope.values() {
                        validate(value)?;
                    }
                }
                _ => (),
            }
        }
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
            // Canonical old binary is a Binary value. Noncanonical payloads
            // use RawLegacy and are rejected above for expression constants.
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
