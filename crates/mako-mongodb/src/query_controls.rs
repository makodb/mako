//! Query settings and sampling require replication. Parse the typed fields
//! before checking deployment eligibility, including in help requests.
use crate::{
    administrative::Request,
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    error::{Error, Result},
    request_fields::Fields,
    request_metadata,
};
use bson::{doc, Bson, Document};
use std::collections::HashSet;

pub(crate) fn help(name: &str) -> &'static str {
    match name {
        "configureQueryAnalyzer" => {
            "Starts or stops collecting metrics about read and write queries against a collection."
        }
        "setQuerySettings" => "Sets the query settings for the query shape of a given query.",
        "removeQuerySettings" => "Removes the query settings for the query shape of a given query.",
        _ => unreachable!(),
    }
}

fn index_namespace(value: &Bson) -> Result<()> {
    const PATH: &str = "IndexHintSpec.ns";
    let ns = value
        .as_document()
        .ok_or_else(|| wrong_type(PATH, value, "object"))?;
    for (key, val) in ns {
        if !matches!(key.as_str(), Some("db" | "coll")) {
            return Err(unknown(PATH, key));
        }
        if !matches!(
            val,
            Bson::Null | Bson::Undefined | Bson::String(_) | Bson::RawString(_)
        ) {
            return Err(wrong_type(&format!("{PATH}.{key}"), val, "string"));
        }
    }
    Ok(())
}

fn index_hint(spec: &Document) -> Result<()> {
    let mut has_indexes = false;
    let mut has_ns = false;
    for (key, value) in spec {
        if matches!(value, Bson::Null | Bson::Undefined) {
            continue;
        }
        match key.as_str() {
            Some("allowedIndexes") => {
                let items = value
                    .as_array()
                    .ok_or_else(|| wrong_type("IndexHintSpec.allowedIndexes", value, "array"))?;
                for item in items {
                    if !matches!(
                        item,
                        Bson::String(_) | Bson::RawString(_) | Bson::Document(_)
                    ) {
                        return Err(Error::new(
                            9,
                            "FailedToParse",
                            "Hint must be a string or an object",
                        ));
                    }
                }
                has_indexes = true;
            }
            Some("ns") => {
                index_namespace(value)?;
                has_ns = true;
            }
            _ => (),
        }
    }
    if !has_indexes {
        return Err(missing("IndexHintSpec.allowedIndexes"));
    }
    if !has_ns {
        return Err(missing("IndexHintSpec.ns"));
    }
    Ok(())
}

fn settings(fields: &Fields<'_>) -> Result<()> {
    let mut seen = HashSet::new();
    for field in &fields.0 {
        let value = field.value.as_ref();
        match field.name.as_str() {
            Some("reject") => {
                crate::collection_stats::parse_flag(&field.name, value)?;
            }
            Some("queryFramework") if field.is_null() => continue,
            Some("queryFramework") => {
                let framework = value.as_str().ok_or_else(|| {
                    wrong_type("setQuerySettings.settings.queryFramework", value, "string")
                })?;
                if !matches!(framework, "classic" | "sbe") {
                    return Err(Error::bad_value(format!("Invalid value for 'queryFramework': expected classic or sbe, but got {framework}")));
                }
            }
            Some("indexHints") => match value {
                Bson::Document(spec) => index_hint(spec)?,
                Bson::Array(hints) => {
                    for (i, hint) in hints.iter().enumerate() {
                        let spec = hint.as_document().ok_or_else(|| {
                            Error::new(
                                10065,
                                "Location10065",
                                format!("invalid parameter: expected an object ({i})"),
                            )
                        })?;
                        index_hint(spec)?;
                    }
                }
                _ => {
                    return Err(Error::new(
                        9,
                        "FailedToParse",
                        "'indexHints' must be an object or an array",
                    ))
                }
            },
            // QuerySettings is a non-strict IDL object, including comment.
            _ => continue,
        }
        field.check_duplicate(&mut seen, "setQuerySettings.settings")?;
    }
    Ok(())
}

fn query_shape(name: &str, fields: &Fields<'_>) -> Result<()> {
    let mut seen = HashSet::new();
    let mut found = false;
    for field in fields.0.iter().skip(1) {
        match field.name.as_str() {
            Some("settings") if name == "setQuerySettings" => {
                if field.is_null() {
                    continue;
                }
                settings(&field.document("setQuerySettings.settings")?)?;
                found = true;
            }
            Some(key) if request_metadata::FIELDS.contains(&key) => continue,
            _ => return Err(unknown(name, &field.name)),
        }
        field.check_duplicate(&mut seen, name)?;
    }
    if name == "setQuerySettings" && !found {
        return Err(missing("setQuerySettings.settings"));
    }
    // The command parameter is an opaque query specification or a 32-byte
    // shape identifier encoded as hexadecimal. Validate it after the options.
    let value = fields.0[0].value.as_ref();
    if value.as_document().is_some() {
        return Ok(());
    }
    let bytes = value
        .as_string_bytes()
        .ok_or_else(|| wrong_types(&format!("{name}.{name}"), value, ""))?;
    if bytes.len() % 2 != 0 || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return Err(Error::bad_value("Hash input is not a hex string"));
    }
    if bytes.len() != 64 {
        return Err(Error::new(
            16,
            "InvalidLength",
            format!("Unsupported SHA256Block hash length: {}", bytes.len() / 2),
        ));
    }
    Ok(())
}

fn analyzer(fields: &Fields<'_>) -> Result<()> {
    const NAME: &str = "configureQueryAnalyzer";
    let mut seen = HashSet::new();
    let mut mode = false;
    for field in fields.0.iter().skip(1) {
        if field.is_null() {
            continue;
        }
        let value = field.value.as_ref();
        match field.name.as_str() {
            Some("mode") => {
                let path = "configureQueryAnalyzer.mode";
                let name = value
                    .as_str()
                    .ok_or_else(|| wrong_type(path, value, "string"))?;
                if !matches!(name, "off" | "full") {
                    return Err(Error::bad_value(format!(
                        "Enumeration value '{name}' for field '{path}' is not a valid value."
                    )));
                }
                mode = true;
            }
            Some("samplesPerSecond") => {
                if crate::compare::rank(value) != 10 {
                    return Err(wrong_types(
                        "configureQueryAnalyzer.samplesPerSecond",
                        value,
                        "int, long, double, decimal",
                    ));
                }
            }
            _ => continue,
        }
        field.check_duplicate(&mut seen, NAME)?;
    }
    if !mode {
        return Err(missing("configureQueryAnalyzer.mode"));
    }
    let path = "configureQueryAnalyzer.configureQueryAnalyzer";
    let field = &fields.0[0];
    if field.is_null() {
        return Err(missing(path));
    }
    let ns = field
        .value
        .as_string_bytes()
        .ok_or_else(|| wrong_type(path, &field.value, "string"))?;
    namespace(ns)
}

pub(crate) fn namespace(ns: &[u8]) -> Result<()> {
    if ns.contains(&0) {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            "namespaces cannot have embedded null characters",
        ));
    }
    let mut parts = ns.splitn(2, |b| *b == b'.');
    request_metadata::database_name(parts.next().unwrap())?;
    if let Some(collection) = parts.next() {
        if collection.starts_with(b".") {
            let mut message = b"Collection names cannot start with '.': ".to_vec();
            message.extend_from_slice(collection);
            return Err(Error::from_bytes(73, "InvalidNamespace", message));
        }
    }
    Ok(())
}

pub(crate) fn execute(
    command: &Document,
    raw: Option<&[u8]>,
    sequences: bool,
    name: &str,
    store: &crate::storage::Store,
    worker: &mut crate::storage::Worker,
) -> Result<Document> {
    let request = Request::parse(command, raw, name, sequences)?;
    if name == "configureQueryAnalyzer" {
        analyzer(&request.fields)?;
    } else {
        query_shape(name, &request.fields)?;
    }
    if request.help_requested()? {
        return Ok(doc! {"help":format!("help for: {name} {}",help(name)),"ok":1.0});
    }
    crate::operation::set_deadline(request.options(true)?);
    if let Some(node) = store.replica.get() {
        if name == "configureQueryAnalyzer" {
            let ns = command
                .get_str(name)
                .map_err(|_| Error::bad_value("invalid query sampling namespace"))?;
            let rate = if command.get_str("mode") == Ok("full") {
                Some(
                    command
                        .get("samplesPerSecond")
                        .and_then(crate::arithmetic::as_double)
                        .filter(|r| *r > 0.0 && *r <= 50.0)
                        .ok_or_else(|| {
                            Error::bad_value("full sampling requires a positive rate at most 50")
                        })?,
                )
            } else {
                None
            };
            return store.configure_sampler(worker, ns, rate);
        }
        return node
            .query_settings
            .change(node, store, worker, name, command);
    }
    let reason = if name == "configureQueryAnalyzer" {
        "configureQueryAnalyzer command is not supported on a standalone mongod".to_owned()
    } else {
        format!("{name} can only run on replica sets or sharded clusters")
    };
    Err(Error::new(20, "IllegalOperation", reason))
}
