//! Client operation inspection and cooperative interruption commands.
use crate::{
    error::{Error, Result},
    read_metadata,
    request_fields::Fields,
    request_metadata,
};
use bson::{doc, Bson, Document};

pub(crate) fn handles(name: &str) -> bool {
    matches!(name, "currentOp" | "killOp")
}

pub(crate) fn execute(
    command: &Document,
    raw: Option<&[u8]>,
    sequences: bool,
    name: &str,
    test_commands: bool,
) -> Result<Document> {
    let fields = match raw {
        Some(bytes) => Fields::raw(
            bson::RawDocument::from_bytes(bytes)
                .map_err(|error| Error::bad_value(error.to_string()))?,
        )?,
        None => Fields::borrowed(command),
    };
    let request = request_metadata::parse(&fields)?;
    request_metadata::api(&request.command)?;
    if request.command.get_bool("apiStrict") == Ok(true) {
        return Err(Error::new(323,"APIStrictError",format!("Provided apiStrict:true, but the command {name} is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api.")));
    }
    if let Some(field) = fields
        .0
        .iter()
        .find(|field| field.name == "$readPreference")
    {
        read_metadata::read_preference_field(field)?;
    }
    if sequences {
        return Err(Error::new(
            40472,
            "Location40472",
            format!("The {name} command does not support document sequences."),
        ));
    }
    request.session.validate(name)?;
    request_metadata::validate_database(&request.database)?;
    if crate::distinct::help_requested(&request.command)? {
        return Ok(doc! {"help":format!("help for: {name} no help defined"), "ok":1.0});
    }
    if request.database != b"admin" {
        return Err(Error::new(
            13,
            "Unauthorized",
            format!("{name} may only be run against the admin database."),
        ));
    }
    let deadline = read_metadata::deadline(&request.command)?;
    if let Some(field) = request_metadata::optional_field(&fields, "readConcern") {
        read_metadata::read_concern_ordered(&field.document("readConcern")?, name)?;
    }
    if request.command.contains_key("writeConcern") {
        return Err(Error::new(
            72,
            "InvalidOptions",
            "Command does not support writeConcern",
        ));
    }
    read_metadata::check_deadline(deadline)?;
    crate::operation::set_deadline(deadline);
    let registry = crate::operation::registry()?;
    if name == "killOp" {
        let value = fields
            .0
            .iter()
            .skip(1)
            .find(|field| field.name == "op")
            .map(|field| field.value.as_ref())
            .ok_or_else(|| Error::new(4, "NoSuchKey", "Missing expected field \"op\""))?;
        if crate::compare::rank(value) != 10 {
            return Err(Error::new(
                14,
                "TypeMismatch",
                format!(
                    "Expected field \"op\" to have numeric type, but found {}",
                    crate::command::bson_type_name(value)
                ),
            ));
        }
        let id = crate::key::numeric_integer(value)?.ok_or_else(|| {
            let mut message = b"Expected field \"op\" to have a value exactly representable as a 64-bit integer, but found op: ".to_vec();
            crate::bson_diagnostic::value(&mut message,value).expect("numeric BSON diagnostic");
            Error::from_bytes(2,"BadValue",message)
        })?;
        let id = i32::try_from(id).map_err(|_| {
            Error::new(
                26823,
                "Location26823",
                format!("invalid op : {id}. Op ID cannot be represented with 32 bits"),
            )
        })?;
        registry.interrupt(id as u32)?;
        return Ok(doc! {"info":"attempting to kill op", "ok":1.0});
    }
    let all = fields
        .0
        .iter()
        .find(|field| field.name == "$all")
        .map(|field| truthy(&field.value))
        .transpose()?
        .unwrap_or(false);
    let predicates: Vec<_> = fields
        .0
        .iter()
        .skip(1)
        .filter(|field| {
            !matches!(
                field.name.as_str(),
                Some("$all") | Some("$ownOps") | Some("$truncateOps")
            ) && !field
                .name
                .as_str()
                .is_some_and(|field| request_metadata::FIELDS.contains(&field))
        })
        .collect();
    let mut filter = Document::new();
    let mut duplicate = false;
    for field in &predicates {
        duplicate |= filter
            .insert(&field.name, field.value.as_ref().clone())
            .is_some();
    }
    if duplicate {
        // Repeated filter fields are conjunctive predicates. Preserve them
        // instead of letting Document's unique-key representation replace one.
        let clauses: Vec<_> = predicates
            .iter()
            .map(|field| {
                let mut clause = Document::new();
                clause.insert(&field.name, field.value.as_ref().clone());
                clause
            })
            .collect();
        filter = doc! {"$and": clauses};
    }
    let context = crate::expression::Context::default();
    let filter = crate::query::Query::parse_with_context(&filter, &context, false)?;
    let mut rows = Vec::new();
    let truncate = !test_commands
        || fields
            .0
            .iter()
            .find(|field| field.name == "$truncateOps")
            .map(|field| truthy(&field.value))
            .transpose()?
            .unwrap_or(true);
    for mut row in registry.snapshot(all)? {
        if truncate {
            crate::operation::truncate(&mut row)?;
        }
        if filter.matches(&crate::expression_value::Value::from_document(row.clone())?)? {
            rows.push(row);
        }
    }
    Ok(doc! {"inprog":rows,"ok":1.0})
}

pub(crate) fn truthy(value: &Bson) -> Result<bool> {
    match value {
        Bson::Null | Bson::Undefined => Ok(false),
        Bson::Boolean(value) => Ok(*value),
        value if crate::compare::rank(value) == 10 => {
            Ok(crate::key::compare_numbers(value, &Bson::Int32(0))? != std::cmp::Ordering::Equal)
        }
        _ => Ok(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn unhex(s: &str) -> Vec<u8> {
        s.as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }
    #[test]
    fn reference_validation_and_kill_replies_match() {
        let mut differences = Vec::new();
        for (index, line) in include_str!("../tests/fixtures/operation_diagnostics.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let (request, expected) = line.split_once('\t').unwrap();
            let bytes = unhex(request);
            let command = crate::codec::decode(&bytes).unwrap();
            let _scope = crate::operation::Scope::ensure(&command, 1).unwrap();
            let name = command
                .keys()
                .next()
                .unwrap()
                .as_str()
                .expect("fixture command name");
            let actual = execute(&command, Some(&bytes), false, name, false)
                .unwrap_or_else(|error| error.response());
            if crate::codec::encode(&actual).unwrap() != unhex(expected) {
                differences.push(format!(
                    "case {index}: {command:?}\nactual {actual:?}\nexpected {:?}",
                    crate::codec::decode(&unhex(expected)).unwrap()
                ));
            }
        }
        assert!(
            differences.is_empty(),
            "{} differences:\n{}",
            differences.len(),
            differences.join("\n")
        );
    }
}
