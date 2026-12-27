//! Structural checks precede execution of every operation. Validation of
//! individual oplog fields runs when the corresponding entry is reached.
use super::*;
use crate::ddl_request::{missing, unknown};

pub(super) fn expected(key: &str, value: &Bson, kind: &str) -> Error {
    Error::new(
        14,
        "TypeMismatch",
        format!(
            "Wrong type for '{key}'. Expected a {kind}, got a {}.",
            bson_type_name(value)
        ),
    )
}

fn absent(kind: &str) -> Error {
    Error::new(
        4,
        "NoSuchKey",
        format!("Wrong type for ''. Expected a {kind}, got a missing."),
    )
}

fn illegal(text: impl Into<String>) -> Error {
    Error::new(20, "IllegalOperation", text)
}

fn enumeration(path: &str, value: &str) -> Error {
    Error::bad_value(format!(
        "Enumeration value '{value}' for field '{path}' is not a valid value."
    ))
}

pub(super) struct Entry<'a> {
    pub raw: &'a Document,
    pub op: &'a str,
    pub db: &'a str,
    pub collection: &'a str,
    nested: Option<Batch<'a>>,
}

const COMMANDS: &[&str] = &[
    "create",
    "drop",
    "dropDatabase",
    "dropIndexes",
    "deleteIndexes",
    "collMod",
    "createIndexes",
    "renameCollection",
    "emptycapped",
    "applyOps",
    "startIndexBuild",
    "commitIndexBuild",
    "abortIndexBuild",
    "commitTransaction",
    "abortTransaction",
    "importCollection",
    "dbCheck",
];

impl<'a> Entry<'a> {
    pub fn parse(
        value: &'a Bson,
        index: usize,
        depth: usize,
        options: Options,
    ) -> Result<Option<Self>> {
        let raw = value
            .as_document()
            .ok_or_else(|| expected(&index.to_string(), value, "object"))?;
        let operation = raw.get("op").ok_or_else(|| absent("string"))?;
        let op = operation
            .as_str()
            .ok_or_else(|| expected("op", operation, "string"))?;
        if op.is_empty() {
            return Err(illegal(format!(
                "\"op\" field value cannot be empty: {index}"
            )));
        }
        let ns = raw
            .get("ns")
            .ok_or_else(|| {
                illegal(format!(
                    "op does not contain required \"ns\" field: {index}"
                ))
            })?
            .as_str()
            .ok_or_else(|| illegal(format!("\"ns\" field is not a string: {index}")))?;
        if ns.contains('\0') {
            return Err(illegal("namespaces cannot have embedded null characters"));
        }
        if ns.is_empty() && op != "n" {
            return Err(illegal(format!(
                "\"ns\" field value cannot be empty when op type is not 'n': {index}"
            )));
        }
        if op.starts_with('n') {
            return Ok(None);
        }
        let (db, collection) = ns.split_once('.').unwrap_or((ns, ""));
        let mut nested = None;
        if op == "c" {
            let body = raw.get("o").ok_or_else(|| absent("object"))?;
            let spec = body
                .as_document()
                .ok_or_else(|| expected("o", body, "object"))?;
            if let Some((name, v)) = spec.iter().next() {
                let name = name
                    .as_str()
                    .ok_or_else(|| Error::bad_value("Invalid command name"))?;
                if !COMMANDS.contains(&name) {
                    return Err(enumeration("commandString", name));
                }
                if name == "applyOps" {
                    let upsert = spec.get_bool("alwaysUpsert").unwrap_or(true);
                    nested = Some(Batch::parse(v, Options { upsert, ..options }, depth + 1)?);
                }
            }
        }
        Ok(Some(Self {
            raw,
            op,
            db,
            collection,
            nested,
        }))
    }

    // Namespace syntax is checked only when execution reaches this
    // entry. A failure here has a plain command error envelope.
    pub fn check_namespace(&self) -> Result<()> {
        let (db, collection) = (self.db, self.collection);
        let ns = self.raw.get_str("ns").expect("validated namespace string");
        if collection.starts_with('.') {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Collection names cannot start with '.': {collection}"),
            ));
        }
        if db.is_empty()
            || collection.is_empty()
            || db.len() > 63
            || db.contains([' ', '/', '\\', '"'])
        {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!(
                    "invalid ns: {}",
                    if collection.is_empty() { db } else { ns }
                ),
            ));
        }
        Ok(())
    }

    pub fn apply(&self, ctx: &mut Context, options: Options) -> Result<bool> {
        let body = self.validate()?;
        if let Some(batch) = &self.nested {
            let mut results = Vec::new();
            if let Some(error) = batch.execute(ctx, &mut results)? {
                return Err(error);
            }
            return Ok(!results.contains(&false));
        }
        if self.op == "c" {
            return self.ddl(ctx, body, options.secondary);
        }
        self.write(ctx, body, options)
    }

    fn ddl(&self, ctx: &mut Context, body: &Document, secondary: bool) -> Result<bool> {
        let name = body
            .keys()
            .next()
            .and_then(|n| n.as_str())
            .ok_or_else(|| Error::bad_value("Invalid key '' found in field 'o'"))?;
        if !matches!(
            name,
            "create"
                | "drop"
                | "dropDatabase"
                | "collMod"
                | "dropIndexes"
                | "deleteIndexes"
                | "renameCollection"
        ) {
            return Err(Error::new(
                115,
                "CommandNotSupported",
                format!("The {name} operation is not supported in applyOps mode"),
            ));
        }
        let mut command = body.clone();
        command.insert("$db", self.db);
        if let Some(v @ Bson::Binary(_)) = self.raw.get("ui") {
            let uuid = bson::Uuid::from_bytes(crate::session::uuid("OplogEntryBase.ui", v)?);
            match name {
                "create" => {
                    ctx.create_with_uuid(&command, Some(uuid), false)?;
                }
                "drop" => {
                    crate::ddl_request::collection(&command, "drop")?;
                    ctx.engine
                        .store
                        .transaction(&mut ctx.worker, |tx| tx.restore_drop(self.db, uuid))?;
                }
                _ => {
                    return Err(Error::unsupported(
                        "applyOps does not support this UUID-targeted catalog command",
                    ))
                }
            }
            return Ok(true);
        }
        // DDL replay must be idempotent on an already initialized catalog.
        let result = if name == "create" && secondary {
            ctx.create_with_uuid(&command, None, true)
        } else {
            ctx.dispatch(&command, name, None)
        };
        match result {
            Ok(_) => Ok(true),
            Err(e)
                if matches!(
                    (name, e.code),
                    ("create", 48)
                        | ("drop" | "collMod" | "dropIndexes" | "deleteIndexes", 26)
                        | ("dropIndexes" | "deleteIndexes", 27)
                ) =>
            {
                if secondary && name != "drop" {
                    OplogEvent::AcceptedCommand.record();
                }
                Ok(true)
            }
            Err(e) => Err(e),
        }
    }

    fn validate(&self) -> Result<&'a Document> {
        let mut body = None;
        for (key, v) in self.raw {
            let path = format!("OplogEntryBase.{key}");
            let Some(k) = key.as_str() else {
                return Err(unknown("OplogEntryBase", key));
            };
            let kind = match k {
                "op" => {
                    if !matches!(self.op, "i" | "u" | "d" | "c") {
                        return Err(enumeration(&path, self.op));
                    }
                    continue;
                }
                "ns" => continue,
                "o" => {
                    if !matches!(v, Bson::Null | Bson::Undefined) {
                        body = Some(
                            v.as_document()
                                .ok_or_else(|| wrong_type(&path, v, "object"))?,
                        );
                    }
                    continue;
                }
                "o2" => "object",
                "ts" => "timestamp",
                "wall" => "date",
                "b" | "fromMigrate" | "checkExistenceForDiffInsert" => "bool",
                "ui" | "fromTenantMigration" => "uuid",
                "t" | "v" | "multiOpType" | "txnRetryCounter" => "number",
                "txnNumber" => "long",
                "lsid" => "session",
                "prevOpTime" | "preImageOpTime" | "postImageOpTime" => "opTime",
                "stmtId" => "statement",
                "destinedRecipient" | "needsRetryImage" => "string",
                "tid" => "objectId",
                _ => return Err(unknown("OplogEntryBase", key)),
            };
            if matches!(v, Bson::Null | Bson::Undefined) {
                if matches!(k, "ts" | "wall") {
                    return Err(missing(&path));
                }
                continue;
            }
            match kind {
                "uuid" => {
                    crate::session::uuid(&path, v)?;
                }
                "session" => {
                    crate::session::Id::parse_at(v, &path)?;
                }
                "opTime" => {
                    let t = v
                        .as_document()
                        .ok_or_else(|| wrong_type(&path, v, "object"))?;
                    let ts = t.get("ts").ok_or_else(|| missing("OpTimeBase.ts"))?;
                    if !matches!(ts, Bson::Timestamp(_)) {
                        return Err(wrong_type("OpTimeBase.ts", ts, "timestamp"));
                    }
                }
                "number" => {
                    if crate::key::numeric_integer(v)?.is_none() {
                        return Err(Error::new(
                            9,
                            "FailedToParse",
                            format!("Expected an integer: {k}: {v}"),
                        ));
                    }
                }
                "statement" => {
                    if !matches!(v, Bson::Int32(_))
                        && !v
                            .as_array()
                            .is_some_and(|a| a.iter().all(|v| matches!(v, Bson::Int32(_))))
                    {
                        return Err(Error::new(
                            8109800,
                            "Location8109800",
                            format!("Field 'stmtId: {v}' is not valid."),
                        ));
                    }
                }
                _ if bson_type_name(v) != kind => return Err(wrong_type(&path, v, kind)),
                _ => (),
            }
        }
        body.ok_or_else(|| missing("OplogEntryBase.o"))
    }
}
