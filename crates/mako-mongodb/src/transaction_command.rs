//! Transaction-ending command contracts for the standalone endpoint.
//! Replicated transactions cannot start here; valid transaction metadata fails
//! session initialization before help, authorization or concern extraction.
use crate::{
    ddl_request::wrong_type,
    error::{Error, Result},
    read_metadata,
    request_fields::Fields,
};
use bson::{doc, Bson, Document};

pub(crate) fn execute(command: &Document, name: &str) -> Result<Document> {
    execute_ordered(&Fields::borrowed(command), name, false)
}

pub(crate) fn execute_raw(bytes: &[u8], name: &str) -> Result<Document> {
    let raw = bson::RawDocument::from_bytes(bytes)
        .map_err(|error| Error::bad_value(error.to_string()))?;
    execute_ordered(&Fields::raw(raw)?, name, false)
}

pub(crate) fn member(command: &Document, raw: Option<&[u8]>, name: &str) -> Result<Document> {
    if let Some(bytes) = raw {
        let raw = bson::RawDocument::from_bytes(bytes)
            .map_err(|error| Error::bad_value(error.to_string()))?;
        execute_ordered(&Fields::raw(raw)?, name, true)
    } else {
        execute_ordered(&Fields::borrowed(command), name, true)
    }
}

fn execute_ordered(fields: &Fields<'_>, name: &str, member: bool) -> Result<Document> {
    let request = crate::request_metadata::parse(fields)?;
    crate::request_metadata::api(&request.command)?;
    if let Some(field) = fields
        .0
        .iter()
        .find(|field| field.name == "$readPreference")
    {
        read_metadata::read_preference_field(field)?;
    }
    let mut seen = std::collections::HashSet::new();
    for (index, field) in fields.0.iter().enumerate() {
        if index == 0 {
            continue;
        }
        let key = field.name.as_str();
        let value = field.value.as_ref();
        if key.is_some_and(|key| crate::request_metadata::FIELDS.contains(&key)) {
            continue;
        }
        let path = format!("{name}.{}", field.name);
        if key != Some("recoveryToken")
            && !(key == Some("commitTimestamp") && name == "commitTransaction")
        {
            return Err(crate::ddl_request::unknown(name, &field.name));
        }
        if field.is_null() {
            continue;
        }
        if key == Some("commitTimestamp") && !matches!(value, Bson::Timestamp(_)) {
            return Err(wrong_type(&path, value, "timestamp"));
        }
        if key == Some("recoveryToken") && !matches!(value, Bson::Document(_)) {
            return Err(wrong_type(&path, value, "object"));
        }
        field.check_duplicate(&mut seen, name)?;
        match key {
            Some("commitTimestamp") if !matches!(value, Bson::Timestamp(_)) => {
                return Err(wrong_type(&path, value, "timestamp"))
            }
            Some("recoveryToken") => {
                let token = field.document(&path)?;
                let mut seen = std::collections::HashSet::new();
                for field in &token.0 {
                    let key = field.name.as_str();
                    let value = field.value.as_ref();
                    if key != Some("recoveryShardId") {
                        return Err(crate::ddl_request::unknown(&path, &field.name));
                    }
                    if field.is_null() {
                        continue;
                    }
                    if !matches!(value, Bson::String(_) | Bson::RawString(_)) {
                        return Err(wrong_type(
                            &format!("{path}.{}", field.name),
                            value,
                            "string",
                        ));
                    }
                    field.check_duplicate(&mut seen, &path)?;
                }
            }
            _ => (),
        }
    }
    if member {
        request.session.member(name)?;
    } else {
        request.session.validate(name)?;
    }
    let database = &request.database;
    crate::request_metadata::validate_database(database)?;
    if crate::distinct::help_requested(&request.command)? {
        let verb = if name == "commitTransaction" {
            "Commits"
        } else {
            "Aborts"
        };
        return Ok(doc! {"help":format!("help for: {name} {verb} a transaction"),"ok":1.0});
    }
    if database != b"admin" {
        return Err(Error::new(
            13,
            "Unauthorized",
            format!("{name} may only be run against the admin database."),
        ));
    }
    let deadline = read_metadata::deadline(&request.command)?;
    if let Some(field) = crate::request_metadata::optional_field(fields, "readConcern") {
        read_metadata::read_concern_ordered(&field.document("readConcern")?, name)?;
    }
    if let Some(field) = fields.0.iter().find(|field| field.name == "writeConcern") {
        crate::write_concern::parse_field(field)?;
    }
    read_metadata::check_deadline(deadline)?;
    if member {
        return Ok(doc! {"ok":1.0});
    }
    Err(Error::new(
        125,
        "CommandFailed",
        format!("{name} must be run within a transaction"),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn unhex(value: &str) -> Vec<u8> {
        value
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }
    #[test]
    fn captured_standalone_contracts_preserve_full_replies() {
        let mut differences = Vec::new();
        let mut count = 0;
        for line in crate::test_fixture("transaction_commands.tsv")
            .lines()
            .chain(crate::test_fixture("transaction_commands_raw.tsv").lines())
            .filter(|line| !line.starts_with('#'))
        {
            let (request, expected) = line.split_once('\t').unwrap();
            let request = crate::codec::decode(&unhex(request)).unwrap();
            let name = request
                .keys()
                .next()
                .unwrap()
                .as_str()
                .expect("fixture command name");
            let actual = execute(&request, name).unwrap_or_else(|error| error.response());
            let expected = crate::codec::decode(&unhex(expected)).unwrap();
            if crate::codec::encode(&actual).unwrap() != crate::codec::encode(&expected).unwrap() {
                differences.push(format!(
                    "case {count}: {request:?}\nactual {actual:?}\nexpected {expected:?}"
                ));
            }
            count += 1;
        }
        assert!(
            differences.is_empty(),
            "{} mismatches:\n{}",
            differences.len(),
            differences.join("\n")
        );
        assert_eq!(count, 3028);
    }

    #[test]
    fn ordered_generic_fields_match_reference_replies() {
        let mut differences = Vec::new();
        let mut count = 0;
        for line in concat!(
            include_str!("../tests/fixtures/transaction_generic.tsv"),
            include_str!("../tests/fixtures/transaction_generic_edges.tsv")
        )
        .lines()
        .filter(|line| !line.starts_with('#'))
        {
            let (command, expected) = line.split_once('\t').unwrap();
            let bytes = unhex(command);
            let document = crate::codec::decode(&bytes).unwrap();
            let name = document
                .keys()
                .next()
                .unwrap()
                .as_str()
                .expect("fixture command name");
            let actual = execute_raw(&bytes, name).unwrap_or_else(|error| error.response());
            if crate::codec::encode(&actual).unwrap() != unhex(expected) {
                differences.push(format!(
                    "case {count}: {document:?}\nactual {actual:?}\nexpected {:?}",
                    crate::codec::decode(&unhex(expected)).unwrap()
                ));
            }
            count += 1;
        }
        assert!(
            differences.is_empty(),
            "{} mismatches:\n{}",
            differences.len(),
            differences.join("\n")
        );
        assert_eq!(count, 2624);
    }
}
