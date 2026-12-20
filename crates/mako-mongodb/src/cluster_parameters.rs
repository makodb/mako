//! Standalone cluster parameters use ordinary config records. Keep the stored
//! BSON unchanged and normalize it on read, including after a restart.
use crate::{
    administrative::Request,
    ddl_request::{missing, wrong_type, wrong_types},
    error::{Error, Result},
    request_fields::Fields,
    storage::{Store, Worker},
};
use bson::{doc, Bson, Document, Timestamp};
use std::collections::{HashMap, HashSet};

mod value;
use value::{defaults, normalize, NAMES};

const DB: &str = "config";
const COLLECTION: &str = "clusterParameters";
const GET: &str = "getClusterParameter";
const SET: &str = "setClusterParameter";
const TIME: &str = "clusterParameterTime";

pub(crate) const COMMANDS: &[(&str, &str)] = &[
    (
        GET,
        "Get in-memory cluster parameter value(s) from this node",
    ),
    (SET, "Set cluster parameter on replica set or node"),
];

fn unknown(name: &[u8]) -> Error {
    let mut message = b"Unknown server parameter: ".to_vec();
    message.extend_from_slice(name);
    Error::from_bytes(4, "NoSuchKey", message)
}

fn selection(target: &Bson) -> Result<Vec<&str>> {
    let path = "getClusterParameter.getClusterParameter";
    match target {
        Bson::String(name) if name == "*" => Ok(NAMES.to_vec()),
        Bson::String(name) => Ok(vec![name]),
        Bson::Array(values) if values.first().is_none_or(|v| v.as_str().is_some()) => {
            let mut names = Vec::with_capacity(values.len());
            for (index, value) in values.iter().enumerate() {
                if !matches!(value, Bson::Null | Bson::Undefined) {
                    names.push(
                        value.as_str().ok_or_else(|| {
                            wrong_type(&format!("{path}.{index}"), value, "string")
                        })?,
                    );
                }
            }
            Ok(names)
        }
        _ => Err(wrong_types(path, target, "string")),
    }
}

fn options(record: &Document) -> Fields<'_> {
    let mut fields = Fields::borrowed(record);
    fields.0.retain(|f| f.name != "_id" && f.name != TIME);
    fields
}

// config.clusterParameters has an intrinsic validator even when a client
// bypasses user-defined collection validators.
pub(crate) fn validate_record(database: &str, collection: &str, record: &Document) -> Result<()> {
    if (database, collection) != (DB, COLLECTION) {
        return Ok(());
    }
    let name = record.get_str("_id").map_err(|_| {
        Error::new(
            96,
            "OperationFailed",
            "Validate with invalid parameter name",
        )
    })?;
    if !NAMES.contains(&name) {
        return Err(Error::new(
            96,
            "OperationFailed",
            "Validate on unknown cluster parameter",
        ));
    }
    normalize(name, &options(record))?;
    Ok(())
}

fn get(names: &[&str], mut read: impl FnMut(&str) -> Result<Option<Document>>) -> Result<Document> {
    if names.is_empty() {
        return Err(Error::bad_value(
            "Must supply at least one cluster server parameter name to getClusterParameter",
        ));
    }
    let mut values = Vec::new();
    let mut cache = HashMap::new();
    let mut size = 0;
    for &name in names {
        if values.len().is_multiple_of(256) {
            crate::session_cache::check_interrupt()?;
        }
        if !NAMES.contains(&name) {
            return Err(unknown(name.as_bytes()));
        }
        let (parameter, bytes) = match cache.entry(name) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let stored = read(name)?;
                let mut parameter = match stored.as_ref() {
                    Some(row)
                        if matches!(
                            row.get(TIME),
                            Some(Bson::Timestamp(_) | Bson::DateTime(_))
                        ) =>
                    {
                        normalize(name, &options(row))?
                    }
                    _ => defaults(name),
                };
                if crate::replica::active() {
                    let when = stored
                        .as_ref()
                        .and_then(|r| r.get_timestamp(TIME).ok())
                        .unwrap_or(Timestamp {
                            time: 0,
                            increment: 0,
                        });
                    let mut timed = doc! {"_id":name,TIME:when};
                    timed.extend(parameter);
                    parameter = timed;
                }
                let bytes = crate::codec::encode(&parameter)?.len();
                entry.insert((parameter, bytes))
            }
        };
        size += *bytes + 2 + values.len().to_string().len();
        if size > crate::MAX_BSON_BYTES {
            return Err(Error::new(
                10334,
                "BSONObjectTooLarge",
                "cluster parameter reply exceeds maximum BSON size",
            ));
        }
        values.push(Bson::Document(parameter.clone()));
    }
    Ok(doc! {"clusterParameters":values,"ok":1.0})
}

fn set(fields: &Fields<'_>, backend: Option<(&Store, &mut Worker)>) -> Result<Document> {
    // The reference consumes the first element of the setter object.
    let first = fields.0.first().ok_or_else(|| unknown(b""))?;
    let name = first
        .name
        .as_str()
        .filter(|s| NAMES.contains(s))
        .ok_or_else(|| unknown(first.name.as_bytes()))?;
    let values = first
        .document(name)
        .map_err(|_| Error::bad_value("Cluster parameter value must be an object"))?;
    if values.0.iter().any(|f| f.name == "_id") {
        return Err(Error::bad_value(
            "Can't have multiple _id fields in one document",
        ));
    }
    normalize(name, &values)?;
    let (store, worker) = backend.ok_or_else(|| {
        Error::unsupported("setClusterParameter requires a configured server engine")
    })?;
    let id = Bson::String(name.into());
    let time = store.cluster_time().unwrap_or(Timestamp {
        time: 0,
        increment: 1,
    });
    let mut record = doc! {"_id":id.clone(), TIME: time};
    for field in values.0 {
        record.insert(field.name, field.value.into_owned());
    }
    store.transaction(worker, |tx| {
        if let Some(old) = tx.get(DB, COLLECTION, &id)? {
            let reference = tx.document_reference(DB, COLLECTION, &old)?;
            let encoded = crate::codec::encode(&record)?;
            if encoded.len() > crate::MAX_BSON_BYTES {
                return Err(Error::new(
                    10334,
                    "BSONObjectTooLarge",
                    "cluster parameter exceeds maximum BSON size",
                ));
            }
            let modified = encoded != crate::codec::encode(&old)?;
            tx.update_scanned(
                DB,
                COLLECTION,
                &reference,
                old,
                crate::update::Applied {
                    log: crate::update::Log::Pipeline,
                    document: record,
                    modified,
                },
            )?;
        } else {
            tx.insert(DB, COLLECTION, &record)?;
        }
        Ok(())
    })?;
    Ok(doc! {"ok":1.0})
}

pub(crate) fn execute(
    command: &Document,
    raw: Option<&[u8]>,
    name: &str,
    help: &str,
    backend: Option<(&Store, &mut Worker)>,
) -> Result<Document> {
    let req = Request::parse(command, raw, name, false)?;
    let target = &req.fields.0[0];
    let mut names = Vec::new();
    if name == GET {
        names = selection(&target.value)?;
    } else if !target.is_null() && target.value.as_document().is_none() {
        return Err(wrong_type(
            "setClusterParameter.setClusterParameter",
            &target.value,
            "object",
        ));
    }
    let mut seen = HashSet::new();
    for field in &req.fields.0[1..] {
        if name == GET
            && field.name == "omitInFTDC"
            && !field.is_null()
            && field.value.as_bool().is_none()
        {
            return Err(wrong_type(
                "getClusterParameter.omitInFTDC",
                &field.value,
                "bool",
            ));
        }
        field.check_duplicate(&mut seen, name)?;
    }
    if name == SET && target.is_null() {
        return Err(missing("setClusterParameter.setClusterParameter"));
    }
    if req.help_requested()? {
        return Ok(doc! {"help":format!("help for: {name} {help}"),"ok":1.0});
    }
    crate::operation::set_deadline(req.options(true)?);
    if name == SET {
        return set(&target.document(name)?, backend);
    }
    if let Some((store, worker)) = backend {
        store.read_transaction(worker, |tx| {
            get(&names, |key| {
                tx.get(DB, COLLECTION, &Bson::String(key.into()))
            })
        })
    } else {
        get(&names, |_| Ok(None))
    }
}
