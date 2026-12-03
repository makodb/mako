//! Typed read requests validate their IDL field before the shared maxTimeMS
//! range/fraction parser. Legacy count and distinct use only that parser.
use crate::error::{Error, Result};
use bson::Bson;

pub(crate) fn idl(name: &str, value: &Bson) -> Result<()> {
    if matches!(value, Bson::Null | Bson::Undefined) {
        return Ok(());
    }
    let (path, types, nonnegative) = match name {
        "find" => (
            "FindCommandRequest.maxTimeMS",
            "double, long, decimal, int",
            true,
        ),
        "aggregate" => ("aggregate.maxTimeMS", "decimal, int, long, double", true),
        "getMore" => ("getMore.maxTimeMS", "int, double, decimal, long", false),
        _ => unreachable!("typed read deadline"),
    };
    let count = crate::key::numeric_i64(value)?
        .ok_or_else(|| crate::ddl_request::wrong_types(path, value, types))?;
    if nonnegative && count < 0 {
        return Err(Error::bad_value(format!(
            "BSON field 'maxTimeMS' value must be >= 0, actual value '{count}'"
        )));
    }
    Ok(())
}
