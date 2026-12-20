//! The public dbCheck command is a BasicCommand. Only after handling help,
//! deadline and concerns does it parse the single-collection or database IDL.
use super::{Check, CollectionId, Mode, Options};
use crate::{
    administrative::Request,
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    error::{Error, Result},
    request_fields::Fields,
    request_metadata,
    storage::{DocumentTransaction, Store, Worker},
    write_concern,
};
use bson::{doc, Bson, Document};
use std::{collections::HashSet, time::Duration};

pub(crate) const HELP: &str = "Validate replica set consistency.\nInvoke with { dbCheck: <collection name/uuid>,\n              minKey: <first key, exclusive>,\n              maxKey: <last key, inclusive>,\n              maxCount: <try to keep a batch within maxCount number of docs>,\n              maxSize: <try to keep a batch withing maxSize of docs (bytes)>,\n              maxDocsPerBatch: <max number of docs/batch>\n              maxBatchTimeMillis: <max time processing a batch in milliseconds>\nto check a collection.\nInvoke with {dbCheck: 1} to check all collections in the database.";

pub(crate) fn execute(
    store: &Store,
    worker: &mut Worker,
    limits: &crate::parameters::Limits,
    command: &Document,
    raw: Option<&[u8]>,
    sequences: bool,
) -> Result<Document> {
    let request = Request::legacy(command, raw, "dbCheck", sequences)?;
    let first = request.fields.0[0].value.as_ref();
    if let Some(name) = first.as_string_bytes() {
        crate::deployment_command::legacy_name(name)?;
    }
    if request.help_requested()? {
        return Ok(doc! {"help":format!("help for: dbCheck {HELP}"), "ok":1.0});
    }
    crate::operation::set_deadline(request.options(false)?);
    let database = request
        .metadata
        .command
        .get_str("$db")
        .map_err(|_| missing("$db"))?;
    let collection = first.as_str();
    let mut options = parse(&request.fields, collection.is_some())?;
    let targets =
        store.read_transaction(worker, |tx| targets(tx, database, collection, &options))?;
    if !targets.is_empty() {
        if options.concern.is_none() {
            if let Some(node) = store.replica.get() {
                let mut wc = node.effective_write(&Document::new())?;
                wc.remove("provenance");
                options.concern = Some(wc);
            }
        }
        let job = Check {
            db: database.into(),
            targets,
            single: collection.is_some(),
            options,
        };
        store.checks.submit(job, limits.check_queue_size())?;
    }
    Ok(doc! {"ok":1.0})
}

fn targets(
    tx: &mut DocumentTransaction<'_>,
    db: &str,
    name: Option<&str>,
    options: &Options,
) -> Result<Vec<CollectionId>> {
    let mut targets = Vec::new();
    if let Some(name) = name {
        if name.is_empty() {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Namespace {db} is not a valid collection name"),
            ));
        }
        let Some(meta) = tx.catalog_entry(db, name)? else {
            if tx.view_definition(db, name)?.is_some() {
                return Err(Error::new(
                    166,
                    "CommandNotSupportedOnView",
                    format!("{name} is a view hence 'dbcheck' is not supported."),
                ));
            }
            return Err(Error::new(
                26,
                "NamespaceNotFound",
                format!("Collection {name} not found"),
            ));
        };
        if db == "local" || name == crate::profiler::COLLECTION {
            return Err(Error::new(
                40619,
                "Location40619",
                format!("Cannot run dbCheck on {db}.{name} because it is not replicated"),
            ));
        }
        targets.push(CollectionId {
            name: name.into(),
            uuid: meta.uuid,
        });
    } else {
        if db == "local" {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                "Cannot run dbCheck on local database",
            ));
        }
        if !matches!(db, "admin" | "config") && !tx.database_exists(db)? {
            return Err(Error::new(
                26,
                "NamespaceNotFound",
                format!("Database {db} not found"),
            ));
        }
        tx.visit_collections(db, |_, name, meta| {
            if name != crate::profiler::COLLECTION {
                targets.push(CollectionId {
                    name: name.into(),
                    uuid: meta.uuid,
                });
            }
            Ok(())
        })?;
    }
    if !options.snapshot {
        let (code, label) = if name.is_some() {
            (6769500, "Location6769500")
        } else {
            (6769501, "Location6769501")
        };
        return Err(Error::new(
            code,
            label,
            "dbCheck no longer supports snapshotRead:false",
        ));
    }
    Ok(targets)
}

fn numeric(key: &str, v: &Bson) -> Result<i64> {
    crate::key::numeric_i64(v)?
        .ok_or_else(|| wrong_types(&format!(".{key}"), v, "decimal, long, int, double"))
}

fn range(key: &str, n: i64, min: i64, max: i64) -> Result<u64> {
    if n < min || n > max {
        let (op, bound) = if n < min { (">=", min) } else { ("<=", max) };
        return Err(Error::bad_value(format!(
            "BSON field '{key}' value must be {op} {bound}, actual value '{n}'"
        )));
    }
    Ok(n as u64)
}

fn parse(fields: &Fields<'_>, single: bool) -> Result<Options> {
    let mut result = Options::default();
    let mut seen = HashSet::new();
    let mut index = None;
    let mut target = false;
    for field in &fields.0 {
        let Some(key) = field.name.as_str() else {
            return Err(unknown("", &field.name));
        };
        if request_metadata::FIELDS.contains(&key) {
            continue;
        }
        let common = matches!(
            key,
            "dbCheck"
                | "maxDocsPerBatch"
                | "maxBatchTimeMillis"
                | "snapshotRead"
                | "batchWriteConcern"
        );
        let specific = matches!(
            key,
            "maxCount"
                | "maxSize"
                | "minKey"
                | "maxKey"
                | "start"
                | "end"
                | "validateMode"
                | "secondaryIndex"
                | "skipLookupForExtraKeys"
                | "bsonValidateMode"
        );
        if !(common || single && specific) {
            return Err(unknown("", &field.name));
        }
        if field.is_null() {
            continue;
        }
        let v = field.value.as_ref();
        let path = format!(".{key}");
        let string = || v.as_str().ok_or_else(|| wrong_type(&path, v, "string"));
        let flag = || {
            write_concern::safe_bool(&path, v, "int, double, bool, decimal, long")
                .map(|n| n.unwrap_or(false))
        };
        let invalid = |s: &str| {
            Error::bad_value(format!(
                "Enumeration value '{s}' for field '{path}' is not a valid value."
            ))
        };
        // IDL checks the element's BSON type before the duplicate bit.
        match key {
            "dbCheck" if single => {
                string()?;
            }
            "dbCheck" | "maxDocsPerBatch" | "maxBatchTimeMillis" | "maxSize" | "maxCount" => {
                numeric(key, v)?;
            }
            "validateMode" | "secondaryIndex" | "bsonValidateMode" => {
                string()?;
            }
            "start" | "end" | "batchWriteConcern" if !matches!(v, Bson::Document(_)) => {
                return Err(wrong_type(&path, v, "object"));
            }
            "snapshotRead" | "skipLookupForExtraKeys" => {
                flag()?;
            }
            _ => (),
        }
        field.check_duplicate(&mut seen, "")?;
        match key {
            "dbCheck" => target = true,
            "maxDocsPerBatch" => result.docs = range(key, numeric(key, v)?, 1, 10_000)?,
            "maxBatchTimeMillis" => {
                result.time = Duration::from_millis(range(key, numeric(key, v)?, 10, 20_000)?)
            }
            "maxCount" => result.count = numeric(key, v)?.max(0) as u64,
            "maxSize" => result.size = numeric(key, v)?.max(0) as u64,
            "snapshotRead" => result.snapshot = flag()?,
            "skipLookupForExtraKeys" => result.skip_lookup = flag()?,
            "batchWriteConcern" => {
                write_concern::default_concern(&field.document(&path)?)?;
                let mut wc = write_concern::effective(v.as_document().expect("checked object"))?;
                wc.remove("provenance");
                result.concern = Some(wc);
            }
            "start" => result.start = v.as_document().cloned(),
            "end" => result.end = v.as_document().cloned(),
            "secondaryIndex" => index = Some(string()?),
            "validateMode" => {
                result.mode = match string()? {
                    "dataConsistency" => Mode::Data,
                    "dataConsistencyAndMissingIndexKeysCheck" => Mode::Missing,
                    "extraIndexKeysCheck" => Mode::Extra,
                    s => return Err(invalid(s)),
                }
            }
            "bsonValidateMode" => {
                result.validation = match string()? {
                    "kDefault" => "kDefault",
                    "kExtended" => "kExtended",
                    "kFull" => "kFull",
                    s => return Err(invalid(s)),
                }
            }
            // FCV 8.0 uses start and end even if legacy bounds are present.
            "minKey" | "maxKey" => (),
            _ => unreachable!(),
        }
    }
    if !target {
        return Err(missing(".dbCheck"));
    }
    if result.mode == Mode::Extra {
        result.index = index.ok_or_else(||Error::new(72,"InvalidOptions",
             "When validateMode is set to extraIndexKeysCheck, the secondaryIndex parameter must be set."))?.into();
    } else if index.is_some() || result.skip_lookup {
        let option = if index.is_some() {
            "secondaryIndex"
        } else {
            "skipLookupForExtraKeys"
        };
        return Err(Error::new(72,"InvalidOptions",format!(
            "When validateMode is set to dataConsistency or dataConsistencyAndMissingIndexKeysCheck, the {option} parameter cannot be set."
        )));
    }
    Ok(result)
}
