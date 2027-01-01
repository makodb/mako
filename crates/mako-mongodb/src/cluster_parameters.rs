//! Cluster parameters use ordinary config records. A standalone or replica
//! primary changes one parameter per request. Normalize stored BSON on read.
use crate::{
    administrative::Request,
    ddl_request::{missing, wrong_type, wrong_types},
    error::{Error, Result},
    request_fields::Fields,
    storage::{Store, Worker},
};
use bson::{doc, Bson, Document, Timestamp};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

mod value;
use value::{defaults, normalize, NAMES};

const DB: &str = "config";
const COLLECTION: &str = "clusterParameters";
const GET: &str = "getClusterParameter";
const SET: &str = "setClusterParameter";
const TIME: &str = "clusterParameterTime";
const LIMIT: &str = "defaultMaxTimeMS";

#[derive(Default)]
pub(crate) struct ReadLimit(AtomicU64);

impl ReadLimit {
    pub(crate) fn publish(&self, millis: u64) {
        self.0.store(millis, Ordering::Release);
    }

    pub(crate) fn budget(&self, name: &str, command: &Document) -> Option<Duration> {
        let millis = self.0.load(Ordering::Acquire);
        if millis == 0
            || !matches!(name, "find" | "count" | "distinct" | "dbHash" | "aggregate")
            || command.contains_key("maxTimeMS")
            || command.get_bool("help") == Ok(true)
            || crate::authorization::access::has_cluster_grant("bypassDefaultMaxTimeMS")
        {
            return None;
        }
        if name == "aggregate"
            && command
                .get_array("pipeline")
                .ok()
                .and_then(|pipeline| pipeline.last()?.as_document())
                .is_some_and(|stage| stage.contains_key("$merge") || stage.contains_key("$out"))
        {
            return None;
        }
        Some(Duration::from_millis(millis))
    }

    pub(crate) fn apply(&self, name: &str, command: &Document) {
        if let Some(duration) = self.budget(name, command) {
            crate::operation::set_deadline(Instant::now().checked_add(duration));
        }
    }
}

// Refresh from the transaction's final state, including direct config
// writes, drops and renames. A rejected transaction never publishes.
pub(crate) fn may_change(entries: &[Document]) -> bool {
    entries.iter().any(|entry| {
        matches!(
            entry.get_str("ns"),
            Ok("config.clusterParameters" | "config.$cmd" | "admin.$cmd")
        )
    })
}

pub(crate) fn read_limit(tx: &mut crate::storage::DocumentTransaction<'_>) -> Result<u64> {
    let Some(row) = tx.get(DB, COLLECTION, &Bson::String(LIMIT.into()))? else {
        return Ok(0);
    };
    if !matches!(row.get(TIME), Some(Bson::Timestamp(_) | Bson::DateTime(_))) {
        return Ok(0);
    }
    normalize(LIMIT, &options(&row))?
        .get_i64("readOperations")
        .ok()
        .and_then(|n| u64::try_from(n).ok())
        .ok_or_else(|| Error::new(1, "InternalError", "invalid stored read time limit"))
}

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
    // The standalone command dispatches on the first BSON element. Keep
    // replicated changes unambiguous before admitting a catalog write.
    let node = backend.as_ref().and_then(|(store, _)| store.replica.get());
    if node.is_some() && fields.0.len() != 1 {
        return Err(Error::bad_value(
            "setClusterParameter requires exactly one parameter",
        ));
    }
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
    store.transaction(worker, |tx| {
        if let Some(node) = node {
            node.check_writable_term()?;
        }
        // Resolve the document generation from the read snapshot before
        // reserving the timestamp, which stages a write in this transaction.
        let previous = if let Some(old) = tx.get(DB, COLLECTION, &id)? {
            Some((tx.document_reference(DB, COLLECTION, &old)?, old))
        } else {
            None
        };
        let when = if node.is_some() {
            tx.advance_replica_time()?
        } else {
            store.update_clock().timestamp()?
        };
        let mut record = doc! {"_id":id.clone(), TIME: when};
        for field in values.0 {
            record.insert(field.name, field.value.into_owned());
        }
        if let Some((reference, old)) = previous {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cluster_read_limit_defaults_only_for_eligible_reads() {
        let limit = ReadLimit::default();
        assert_eq!(limit.budget("find", &doc! {}), None);
        limit.publish(41);
        for name in ["find", "count", "aggregate", "distinct", "dbHash"] {
            assert_eq!(
                limit.budget(name, &doc! {}),
                Some(Duration::from_millis(41))
            );
            for value in [0, 1, 5000] {
                assert_eq!(limit.budget(name, &doc! {"maxTimeMS":value}), None);
            }
        }
        for name in ["insert", "delete", "update", "findAndModify", "getMore"] {
            assert_eq!(limit.budget(name, &doc! {}), None);
        }
        for op in ["$out", "$merge"] {
            let cmd = doc! {"aggregate":"source","pipeline":[{"$match":{}},{op:"target"}]};
            assert_eq!(limit.budget("aggregate", &cmd), None);
        }
        let cmd = doc! {"aggregate":"source","pipeline":[{"$match":{}},{"$count":"n"}]};
        assert_eq!(
            limit.budget("aggregate", &cmd),
            Some(Duration::from_millis(41))
        );
    }

    #[test]
    fn standalone_cluster_parameters_update_and_reset_one_setting_at_a_time() -> Result<()> {
        // cluster.standalone / cluster.local_set and cluster.single / cluster.one_effect.
        // Read both settings after every write, including both compound input orders.
        let store = Store::in_memory()?;
        let mut worker = store.attach_worker()?;
        let images = "changeStreamOptions";
        let mut run = |name: &str, value: Bson| {
            execute(
                &doc! {name:value,"$db":"admin"},
                None,
                name,
                "",
                Some((&store, &mut worker)),
            )
        };
        let read = || Bson::Array(vec![LIMIT.into(), images.into()]);
        let settings = |ms: i64, seconds: Bson| {
            vec![
                Bson::Document(doc! {"_id":LIMIT,"readOperations":ms}),
                Bson::Document(
                    doc! {"_id":images,"preAndPostImages":{"expireAfterSeconds":seconds}},
                ),
            ]
        };
        let limit = |ms| doc! {"readOperations":ms};
        let expiry = |seconds: Bson| doc! {"preAndPostImages":{"expireAfterSeconds":seconds}};
        assert_eq!(
            run(GET, read())?.get_array("clusterParameters").unwrap(),
            &settings(0, "off".into())
        );
        for (changes, expected) in [
            (doc! {LIMIT:limit(513)}, settings(513, "off".into())),
            (
                doc! {images:expiry(71.into())},
                settings(513, 71_i64.into()),
            ),
            (
                doc! {LIMIT:limit(627),images:expiry(83.into())},
                settings(627, 71_i64.into()),
            ),
            (
                doc! {images:expiry(91.into()),LIMIT:limit(752)},
                settings(627, 91_i64.into()),
            ),
            (doc! {LIMIT:limit(0)}, settings(0, 91_i64.into())),
            (
                doc! {images:expiry("off".into())},
                settings(0, "off".into()),
            ),
        ] {
            assert_eq!(run(SET, changes.into())?.get_f64("ok"), Ok(1.0));
            assert_eq!(
                run(GET, read())?.get_array("clusterParameters").unwrap(),
                &expected
            );
        }
        Ok(())
    }

    #[test]
    fn rejected_cluster_parameters_never_apply_a_later_field() -> Result<()> {
        // cluster.one_effect requires no catalog change on rejection.
        let store = Store::in_memory()?;
        let mut worker = store.attach_worker()?;
        for (changes, code) in [
            (doc! {}, 4),
            (doc! {"unknownSetting":{}, LIMIT:{"readOperations":319}}, 4),
            (
                doc! {LIMIT:{"readOperations":-13}, "changeStreams":{"expireAfterSeconds":245}},
                2,
            ),
        ] {
            let reply = execute(
                &doc! {SET:changes, "$db":"admin"},
                None,
                SET,
                "",
                Some((&store, &mut worker)),
            );
            assert_eq!(reply.unwrap_err().code, code);
            store.read_transaction(&mut worker, |tx| {
                assert!(tx.scan(DB, COLLECTION, None, 1)?.is_empty());
                Ok(())
            })?;
        }
        Ok(())
    }
}
