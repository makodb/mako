//! Schema equality treats object field order as insignificant, including in arrays.
use crate::{error::Result, session_cache::check_interrupt};
use bson::Bson;
pub(super) fn key(value: &Bson) -> Result<Vec<u8>> {
    crate::ordered_key::encode(&canonical(value)?)
}
fn canonical(value: &Bson) -> Result<Bson> {
    check_interrupt()?;
    Ok(match value {
        Bson::Document(document) => {
            let mut fields = document.iter().collect::<Vec<_>>();
            fields.sort_by(|a, b| a.0.cmp(b.0));
            Bson::Document(
                fields
                    .into_iter()
                    .map(|(name, value)| Ok((name.clone(), canonical(value)?)))
                    .collect::<Result<_>>()?,
            )
        }
        Bson::Array(values) => Bson::Array(values.iter().map(canonical).collect::<Result<_>>()?),
        value => value.clone(),
    })
}
