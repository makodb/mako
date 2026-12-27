//! Feature-version commands for an 8.0 standalone. Downgrade would also
//! require changing catalog and query behavior for older binaries.
use crate::{
    administrative::Request,
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    error::{Error, Result},
    request_fields::Field,
    request_metadata,
    storage::{Store, Worker},
};
use bson::{doc, Bson, Document};
use std::collections::HashSet;

const FCV: &str = "setFeatureCompatibilityVersion";
const COMPACT: &str = "compactStructuredEncryptionData";
const INFO: &str = "compactStructuredEncryptionData.encryptionInformation";
const HELP:&str="Set the featureCompatibilityVersion used by this cluster. If set to '7.0', then features introduced in versions greater than '7.0' will be disabled If set to '7.3', then features introduced in '8.0' will be disabled. If set to '8.0', then '8.0' features are enabled, and all nodes in the cluster must be binary version 8.0. See https://docs.mongodb.com/master/release-notes/7.0-compatibility/#feature-compatibility.";
pub(crate) const COMMANDS: &[(&str, &str, bool)] =
    &[(FCV, HELP, true), (COMPACT, "no help defined", false)];

fn version(req: &Request<'_>) -> Result<Document> {
    let target = &req.fields.0[0];
    let path = "setFeatureCompatibilityVersion.setFeatureCompatibilityVersion";
    // This legacy command resolves its namespace and checks generic
    // options before parsing the typed feature-version request.
    if let Some(value) = target.value.as_string_bytes() {
        crate::deployment_command::legacy_name(value)?;
    }
    if req.help_requested()? {
        return Ok(doc! {"help":format!("help for: {FCV} {HELP}"),"ok":1.0});
    }
    crate::operation::set_deadline(req.check_options(true, true)?);
    let mut confirmed = false;
    let mut seen = HashSet::new();
    for field in &req.fields.0[1..] {
        let value = field.value.as_ref();
        match field.name.as_str() {
            Some(key @ ("confirm" | "fromConfigServer")) => {
                confirmed |= crate::write_concern::safe_bool(
                    &format!("{FCV}.{key}"),
                    value,
                    "decimal, bool, long, int, double",
                )?
                .unwrap_or(false);
            }
            Some("phase") if !field.is_null() => {
                let phase = value.as_str().ok_or_else(|| {
                    wrong_type("setFeatureCompatibilityVersion.phase", value, "string")
                })?;
                if !matches!(phase, "start" | "prepare" | "complete") {
                    return Err(Error::bad_value(format!(
                        "Enumeration value '{phase}' for field '{FCV}.phase' is not a valid value."
                    )));
                }
            }
            Some("changeTimestamp") if !field.is_null() && !matches!(value, Bson::Timestamp(_)) => {
                return Err(wrong_type(
                    "setFeatureCompatibilityVersion.changeTimestamp",
                    value,
                    "timestamp",
                ));
            }
            Some("phase" | "changeTimestamp") => (),
            Some(key) if request_metadata::FIELDS.contains(&key) => continue,
            _ => return Err(unknown(FCV, &field.name)),
        }
        field.check_duplicate(&mut seen, FCV)?;
    }
    let requested = target.value.as_str().ok_or_else(|| {
        if target.is_null() {
            missing(path)
        } else {
            wrong_type(path, &target.value, "string")
        }
    })?;
    if !matches!(requested, "7.0" | "7.3" | "8.0") {
        return Err(Error::new(4926900,"Location4926900",format!("Invalid feature compatibility version value '{requested}'; expected '7.0' or '7.3' or '8.0'. See https://docs.mongodb.com/master/release-notes/7.0-compatibility/#feature-compatibility.")));
    }
    if !confirmed {
        return Err(Error::new(7369100,"Location7369100","Once you have downgraded the FCV, if you choose to downgrade the binary version, it will require support assistance. Please re-run this command with 'confirm: true' to acknowledge this and continue with the FCV downgrade."));
    }
    match requested {
        "8.0" => Ok(doc!{"ok":1.0}),
        "7.3" => Err(Error::new(
            5147403, "Location5147403",
            "cannot set featureCompatibilityVersion to '7.3' while featureCompatibilityVersion is '8.0'",
        )),
        _ => Err(Error::unsupported(
            "Mako does not support downgrading featureCompatibilityVersion to 7.0",
        )),
    }
}

fn encryption_information(field: &Field<'_>) -> Result<()> {
    let mut schema = false;
    let mut seen = HashSet::new();
    let fields = field.document(INFO)?;
    for entry in &fields.0 {
        let value = entry.value.as_ref();
        match entry.name.as_str() {
            Some("schema") if !entry.is_null() => {
                if value.as_document().is_none() {
                    return Err(wrong_type(&format!("{INFO}.schema"), value, "object"));
                }
                schema = true;
            }
            Some("type") if !entry.is_null() && crate::compare::rank(value) != 10 => {
                return Err(wrong_types(
                    &format!("{INFO}.type"),
                    value,
                    "decimal, int, long, double",
                ));
            }
            Some("crudProcessed") if !entry.is_null() && value.as_bool().is_none() => {
                return Err(wrong_type(&format!("{INFO}.crudProcessed"), value, "bool"));
            }
            Some("schema" | "type" | "crudProcessed") => (),
            _ => return Err(unknown(INFO, &entry.name)),
        }
        entry.check_duplicate(&mut seen, INFO)?;
    }
    if !schema {
        return Err(missing(&format!("{INFO}.schema")));
    }
    Ok(())
}

fn compact(req: &Request<'_>, backend: Option<(&Store, &mut Worker)>) -> Result<Document> {
    let mut tokens = false;
    let mut seen = HashSet::new();
    for field in &req.fields.0[1..] {
        match field.name.as_str() {
            Some("compactionTokens") if !field.is_null() => {
                if field.value.as_document().is_none() {
                    return Err(wrong_type(
                        "compactStructuredEncryptionData.compactionTokens",
                        &field.value,
                        "object",
                    ));
                }
                tokens = true;
            }
            Some("encryptionInformation") if !field.is_null() => encryption_information(field)?,
            Some("compactionTokens" | "encryptionInformation") => (),
            Some(key) if request_metadata::FIELDS.contains(&key) => continue,
            _ => return Err(unknown(COMPACT, &field.name)),
        }
        field.check_duplicate(&mut seen, COMPACT)?;
    }
    if !tokens {
        return Err(missing("compactStructuredEncryptionData.compactionTokens"));
    }
    let (db, coll) = req.collection()?;
    if req.help_requested()? {
        return Ok(doc! {"help":format!("help for: {COMPACT} no help defined"),"ok":1.0});
    }
    crate::operation::set_deadline(req.options(false)?);
    let (store, worker) = backend.ok_or_else(|| {
        Error::unsupported("compactStructuredEncryptionData requires a configured server engine")
    })?;
    store.read_transaction(worker, |tx| {
        if !matches!(db, "admin" | "config" | "local") && !tx.database_exists(db)? {
            return Err(Error::new(
                26,
                "NamespaceNotFound",
                format!("Database '{db}' does not exist"),
            ));
        }
        if tx.view_definition(db, coll)?.is_some() {
            return Err(Error::new(
                166,
                "CommandNotSupportedOnView",
                "Cannot compact structured encryption data on a view",
            ));
        }
        if tx.collection_read_identity(db, coll)?.is_none() {
            return Err(Error::new(
                26,
                "NamespaceNotFound",
                format!("Collection '{db}.{coll}' does not exist"),
            ));
        }
        // No catalog entry can currently carry an encryptedFields definition.
        Err(Error::new(
            6346807,
            "Location6346807",
            "Target namespace is not an encrypted collection",
        ))
    })
}

pub(crate) fn execute(
    command: &Document,
    raw: Option<&[u8]>,
    name: &str,
    sequences: bool,
    backend: Option<(&Store, &mut Worker)>,
) -> Result<Document> {
    if name == FCV {
        version(&Request::legacy(command, raw, name, sequences)?)
    } else {
        compact(&Request::parse(command, raw, name, false)?, backend)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Context, Engine};

    #[test]
    fn confirmed_downgrade_fails_without_changing_version() {
        let mut client = Context::new(Engine::new(Store::in_memory().unwrap())).unwrap();
        let set = doc! {FCV:"7.0","confirm":true,"$db":"admin"};
        assert_eq!(client.execute(&set, 1).get_i32("code"), Ok(115));
        let get = doc! {"getParameter":1,"featureCompatibilityVersion":1,"$db":"admin"};
        assert_eq!(
            client.execute(&get, 1),
            doc! {"featureCompatibilityVersion":{"version":"8.0"},"ok":1.0}
        );
    }
}
