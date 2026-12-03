//! Transaction-ending command contracts for the standalone endpoint.
//! Replicated transactions cannot start here; valid transaction metadata fails
//! session initialization before help, authorization or concern extraction.
use crate::{
    ddl_request::{field, missing, wrong_type},
    error::{Error, Result},
    read_metadata,
    session::Metadata,
};
use bson::{doc, Bson, Document};

pub(crate) fn execute(command: &Document, name: &str) -> Result<Document> {
    let metadata = Metadata::parse_with_help(command)?;
    api(command)?;
    if let Some(value) = command.get("$readPreference") {
        read_metadata::read_preference(value)?;
    }
    let database = command.get_str("$db").map_err(|_| missing("$db"))?;
    // DatabaseName construction precedes IDL fields; the remaining namespace
    // checks happen after session initialization.
    let problem = if database.contains('\0') {
        Some("namespace cannot have embedded null characters".to_owned())
    } else if database.len() > 63 {
        Some(format!(
            "db name must be at most 63 characters, found: {}",
            database.len()
        ))
    } else if database.contains('.') {
        Some(format!(
            "'.' is an invalid character in a db name: {database}"
        ))
    } else {
        None
    };
    if let Some(problem) = problem {
        return Err(Error::new(73, "InvalidNamespace", problem));
    }
    for (key, value) in command {
        if key != "commitTimestamp" || name != "commitTransaction" {
            field(
                name,
                key,
                &[
                    name,
                    "recoveryToken",
                    "readConcern",
                    "writeConcern",
                    "help",
                    "maxTimeMS",
                ],
            )?;
        }
        if matches!(value, Bson::Null | Bson::Undefined) {
            continue;
        }
        let path = format!("{name}.{key}");
        match key.as_str() {
            "commitTimestamp" if !matches!(value, Bson::Timestamp(_)) => {
                return Err(wrong_type(&path, value, "timestamp"));
            }
            "recoveryToken" => {
                let token = value
                    .as_document()
                    .ok_or_else(|| wrong_type(&path, value, "object"))?;
                for (key, value) in token {
                    if key != "recoveryShardId" {
                        return Err(Error::new(
                            40415,
                            "IDLUnknownField",
                            format!("BSON field '{path}.{key}' is an unknown field."),
                        ));
                    }
                    if !matches!(
                        value,
                        Bson::Null | Bson::Undefined | Bson::String(_) | Bson::RawString(_)
                    ) {
                        return Err(wrong_type(&format!("{path}.{key}"), value, "string"));
                    }
                }
            }
            _ => (),
        }
    }
    metadata.validate(name)?;
    if database.is_empty() || database.chars().any(|c| " /\\\"".contains(c)) {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("Invalid database name: '{database}'"),
        ));
    }
    if crate::distinct::help_requested(command)? {
        let verb = if name == "commitTransaction" {
            "Commits"
        } else {
            "Aborts"
        };
        return Ok(doc! {"help": format!("help for: {name} {verb} a transaction"), "ok":1.0});
    }
    if database != "admin" {
        return Err(Error::new(
            13,
            "Unauthorized",
            format!("{name} may only be run against the admin database."),
        ));
    }
    let deadline = read_metadata::deadline(command)?;
    read_metadata::read_concern(command, name)?;
    crate::write_concern::parse(command)?;
    read_metadata::check_deadline(deadline)?;
    Err(Error::new(
        125,
        "CommandFailed",
        format!("{name} must be run within a transaction"),
    ))
}

fn api(command: &Document) -> Result<()> {
    let version = command.get("apiVersion").and_then(Bson::as_string_bytes);
    if version.is_none()
        && ["apiStrict", "apiDeprecationErrors"]
            .iter()
            .any(|key| command.get_bool(key).is_ok())
    {
        return Err(Error::new(
            4886600,
            "Location4886600",
            "Provided apiStrict and/or apiDeprecationErrors without passing apiVersion",
        ));
    }
    match version {
        None | Some(b"1") => Ok(()),
        Some(b"2") => Err(Error::new(
            322,
            "APIVersionError",
            "Cannot accept API version 2",
        )),
        Some(_) => Err(Error::new(
            322,
            "APIVersionError",
            "API version must be \"1\"",
        )),
    }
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
        for line in concat!(
            include_str!("../tests/fixtures/transaction_commands.tsv"),
            include_str!("../tests/fixtures/transaction_commands_raw.tsv")
        )
        .lines()
        .filter(|line| !line.starts_with('#'))
        {
            let (request, expected) = line.split_once('\t').unwrap();
            let request = crate::codec::decode(&unhex(request)).unwrap();
            let name = request.keys().next().unwrap();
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
}
