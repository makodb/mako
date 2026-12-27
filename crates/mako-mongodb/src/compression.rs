//! Handshake offers are connection state; response compression follows each
//! incoming message's compressor, independently of these offers.
use crate::{ddl_request::wrong_type, error::Result};
use bson::{Bson, Document};
use mako_mongodb_compression::Algorithm;

pub(crate) fn requested(command: &Document) -> Result<Option<Vec<Algorithm>>> {
    let Some(value) = command.get("compression") else {
        return Ok(None);
    };
    if matches!(value, Bson::Null | Bson::Undefined) {
        return Ok(None);
    }
    let values = value
        .as_array()
        .ok_or_else(|| wrong_type("hello.compression", value, "array"))?;
    let mut supported = Vec::new();
    for (index, value) in values.iter().enumerate() {
        if matches!(value, Bson::Null | Bson::Undefined) {
            continue;
        }
        let name = value
            .as_string_bytes()
            .ok_or_else(|| wrong_type(&format!("hello.compression.{index}"), value, "string"))?;
        if let Some(algorithm) = Algorithm::from_name(name) {
            supported.push(algorithm);
        }
    }
    Ok(Some(supported))
}

pub(crate) fn append(response: &mut Document, algorithms: &[Algorithm]) {
    response.remove("compression");
    if !algorithms.is_empty() {
        response.insert(
            "compression",
            algorithms
                .iter()
                .map(|algorithm| Bson::String(algorithm.name().into()))
                .collect::<Vec<_>>(),
        );
    }
}

#[derive(Default)]
pub(crate) struct Negotiation(Vec<Algorithm>);

impl Negotiation {
    pub(crate) fn accept(&mut self, command: &Document, response: &mut Document) -> Result<()> {
        if let Some(algorithms) = requested(command)? {
            self.0 = algorithms;
        }
        append(response, &self.0);
        Ok(())
    }
}

#[cfg(test)]
#[path = "compression_tests.rs"]
mod tests;
