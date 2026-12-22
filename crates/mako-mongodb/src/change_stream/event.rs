//! Expand one durable oplog entry at a time. Transaction operations retain
//! their ordinal even when an earlier operation is outside the watch scope.
use super::*;
use bson::DateTime;

pub(super) struct Frame {
    pub(super) at: Timestamp,
    wall: DateTime,
    transaction: Document,
    entries: std::iter::Enumerate<std::vec::IntoIter<Bson>>,
}

pub(super) struct Event {
    pub(super) row: Document,
    pub(super) token: Document,
    pub(super) invalid: bool,
    uuid: Option<Bson>,
    index: u32,
    delta: Option<Document>,
}

impl Frame {
    pub(super) fn new(mut entry: Document) -> Result<Self> {
        let at = entry.get_timestamp("ts").map_err(|_| malformed())?;
        let wall = *entry.get_datetime("wall").map_err(|_| malformed())?;
        let mut transaction = Document::new();
        let group = if entry.get_str("op") == Ok("c") {
            entry
                .get_document_mut("o")
                .ok()
                .and_then(|o| o.remove("applyOps"))
        } else {
            None
        };
        let entries = if let Some(Bson::Array(operations)) = group {
            if !entry.contains_key("stmtId") {
                for name in ["txnNumber", "lsid"] {
                    if let Some(value) = entry.remove(name) {
                        transaction.insert(name, value);
                    }
                }
            }
            operations
        } else {
            vec![entry.into()]
        };
        Ok(Self {
            at,
            wall,
            transaction,
            entries: entries.into_iter().enumerate(),
        })
    }

    pub(super) fn next(&mut self, options: &Options, output: &mut VecDeque<Event>) -> Result<bool> {
        let Some((index, op)) = self.entries.next() else {
            return Ok(false);
        };
        let op = op.as_document().ok_or_else(malformed)?;
        let kind = op.get_str("op").map_err(|_| malformed())?;
        // Ordinary notes have a caller-supplied payload. Only the routing
        // journal attaches namespace, UUID and a separate placement record.
        let placement = if kind == "n" {
            let Ok(description) = op.get_document("o2") else {
                return Ok(true);
            };
            if !options.expanded
                || !matches!(op.get("ui"), Some(Bson::Binary(id)) if id.bytes.len() == 16)
                || !description
                    .get_str("shardCollection")
                    .is_ok_and(|s| !s.is_empty() && op.get_str("ns") == Ok(s))
            {
                return Ok(true);
            }
            Some(description)
        } else {
            None
        };
        let ns = op.get_str("ns").map_err(|_| malformed())?;
        let (db, coll) = ns.split_once('.').ok_or_else(malformed)?;
        let body = op.get_document("o").map_err(|_| malformed())?;
        let mut uuid = op.get("ui");
        let change = match kind {
            "n" if options.matches(db, Some(coll)) => {
                let details = placement
                    .and_then(|d| d.get_document("operationDescription").ok())
                    .ok_or_else(malformed)?;
                Change {
                    kind: "shardCollection",
                    details: doc! {"ns":namespace(db,coll),"operationDescription":details},
                    invalidates: false,
                }
            }
            "i" if coll == "system.views" && options.expanded && options.matches(db, None) => {
                // The committed insert owns the position, but its UUID belongs
                // to the internal catalog. Views have no collection UUID.
                let view = crate::view::Definition::decode(db, body)?;
                if view.source.strip_prefix(crate::timeseries::PREFIX) == Some(view.name.as_str()) {
                    return Ok(true);
                }
                uuid = None;
                let mut create = doc! {"create": &view.name};
                create.extend(view.options());
                match Change::command(options, db, op, &create)? {
                    Some(c) => c,
                    None => return Ok(true),
                }
            }
            "i" | "u" | "d" if options.matches(db, Some(coll)) => {
                Change::data(options, kind, db, coll, op, body)?
            }
            "c" => match Change::command(options, db, op, body)? {
                Some(c) => c,
                None => return Ok(true),
            },
            _ => return Ok(true),
        };
        let index = index as u32;
        let mut identity = doc! {"operationType":change.kind};
        if let Some(key) = change.details.get("documentKey") {
            identity.insert("documentKey", key.clone());
        } else if let Some(description) = change.details.get("operationDescription") {
            identity.insert("operationDescription", description.clone());
        }
        let token = token::event(self.at, index, false, uuid, &identity, None)?;
        let mut row = self.transaction.clone();
        if let Some(to) = change.details.get("to") {
            row.insert("to", to.clone());
        }
        row.extend(doc! {"_id":&token,"operationType":change.kind,"clusterTime":self.at});
        if options.expanded {
            if let Some(ui) = uuid {
                row.insert("collectionUUID", ui.clone());
            }
        }
        row.insert("wallTime", self.wall);
        if !options.expanded && change.kind == "rename" {
            let mut details = change.details;
            details.remove("operationDescription");
            row.extend(details);
        } else {
            row.extend(change.details);
        }
        output.push_back(Event {
            row,
            token,
            invalid: false,
            uuid: uuid.cloned(),
            index,
            delta: if change.kind == "update"
                && matches!(options.full.as_str(), "required" | "whenAvailable")
            {
                body.get_document("diff").ok().cloned()
            } else {
                None
            },
        });
        if change.invalidates {
            let token = token::event(self.at, index, true, uuid, &identity, None)?;
            let row = doc! {"_id":&token,"operationType":"invalidate","clusterTime":self.at,"wallTime":self.wall};
            output.push_back(Event {
                row,
                token,
                invalid: true,
                uuid: None,
                index,
                delta: None,
            });
        }
        Ok(true)
    }
}

struct Change {
    kind: &'static str,
    details: Document,
    invalidates: bool,
}

fn namespace(db: &str, coll: &str) -> Document {
    doc! {"db":db,"coll":coll}
}

impl Change {
    fn data(
        options: &Options,
        op: &str,
        db: &str,
        coll: &str,
        record: &Document,
        body: &Document,
    ) -> Result<Self> {
        let detail = match op {
            "i" => "insert",
            "d" => "delete",
            _ if body.get_i32("$v") == Ok(2) && body.contains_key("diff") => "update",
            _ => "replace",
        };
        let mut details = Document::new();
        if matches!(detail, "insert" | "replace") {
            details.insert("fullDocument", body.clone());
        } else if detail == "update" && options.full != "default" {
            details.insert("fullDocument", Bson::Null);
        }
        details.insert("ns", namespace(db, coll));
        let key = if op == "u" {
            record.get_document("o2").map_err(|_| malformed())?.clone()
        } else {
            doc! {"_id":body.get("_id").ok_or_else(malformed)?}
        };
        details.insert("documentKey", key);
        if detail == "update" {
            if options.raw {
                details.insert("rawUpdateDescription", body.clone());
            } else {
                let delta = body.get_document("diff").map_err(|_| malformed())?;
                details.insert(
                    "updateDescription",
                    description::update(delta, options.expanded)?,
                );
            }
        }
        Ok(Self {
            kind: detail,
            details,
            invalidates: false,
        })
    }

    fn command(
        options: &Options,
        db: &str,
        record: &Document,
        body: &Document,
    ) -> Result<Option<Self>> {
        let command = body
            .keys()
            .next()
            .and_then(bson::FieldName::as_str)
            .ok_or_else(malformed)?;
        let collection = options.collection.is_some();
        if command == "dropDatabase" {
            return Ok((!collection && options.matches(db, None)).then(|| Self {
                kind: "dropDatabase",
                details: doc! {"ns":{"db":db}},
                invalidates: !options.cluster,
            }));
        }
        if command == "renameCollection" {
            let (source_db, from) = body
                .get_str(command)
                .ok()
                .and_then(|v| v.split_once('.'))
                .ok_or_else(malformed)?;
            let (to_db, to) = body
                .get_str("to")
                .ok()
                .and_then(|v| v.split_once('.'))
                .ok_or_else(malformed)?;
            if !options.matches(source_db, Some(from)) && !options.matches(to_db, Some(to)) {
                return Ok(None);
            }
            let mut description = doc! {"to":namespace(to_db,to)};
            if let Some(target) = body.get("dropTarget") {
                description.insert("dropTarget", target.clone());
            }
            return Ok(Some(Self {
                kind: "rename",
                details: doc! {"to":namespace(to_db,to),"ns":namespace(source_db,from),"operationDescription":description},
                invalidates: collection,
            }));
        }
        let Ok(coll) = body.get_str(command) else {
            return Ok(None);
        };
        if !options.matches(db, Some(coll)) {
            return Ok(None);
        }
        let mut details = doc! {"ns":namespace(db,coll)};
        if command == "drop" {
            return Ok(Some(Self {
                kind: "drop",
                details,
                invalidates: collection,
            }));
        }
        if !options.expanded {
            return Ok(None);
        }
        let without_name = || {
            let mut doc = body.clone();
            doc.remove(command);
            doc
        };
        let kind = match command {
            "create" => {
                details.insert("operationDescription", without_name());
                details.insert(
                    "nsType",
                    if body.contains_key("viewOn") {
                        "view"
                    } else if body.contains_key("timeseries") {
                        "timeseries"
                    } else {
                        "collection"
                    },
                );
                "create"
            }
            "createIndexes" => {
                details.insert("operationDescription", doc! {"indexes":[without_name()]});
                "createIndexes"
            }
            "commitIndexBuild" => {
                details.insert(
                    "operationDescription",
                    doc! {"indexes":body.get("indexes").ok_or_else(malformed)?},
                );
                "createIndexes"
            }
            "dropIndexes" => {
                details.insert(
                    "operationDescription",
                    doc! {"indexes":[record.get("o2").ok_or_else(malformed)?]},
                );
                "dropIndexes"
            }
            "collMod" => {
                details.insert("operationDescription", without_name());
                if let Ok(prior) = record.get_document("o2") {
                    let mut before = Document::new();
                    for field in ["collectionOptions", "indexOptions"] {
                        if let Some(value) = prior.get(format!("{field}_old")) {
                            before.insert(field, value.clone());
                        }
                    }
                    if !before.is_empty() {
                        details.insert("stateBeforeChange", before);
                    }
                }
                "modify"
            }
            _ => return Ok(None),
        };
        Ok(Some(Self {
            kind,
            details,
            invalidates: false,
        }))
    }
}

fn unavailable(row: &Document, post: bool) -> Result<()> {
    let reason = if post {
        "a post-image for all update events, but the post-image"
    } else {
        "a pre-image for all update, delete and replace events, but the pre-image"
    };
    let mut message =
        format!("Change stream was configured to require {reason} was not found for event: ")
            .into_bytes();
    let summary = doc! {"operationType":&row["operationType"],"ns":&row["ns"],"clusterTime":&row["clusterTime"]};
    crate::bson_diagnostic::document(&mut message, &summary)?;
    Err(Error::from_bytes(47, "NoMatchingDocument", message))
}

impl Event {
    pub(super) fn images(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        options: &Options,
    ) -> Result<()> {
        let row = &mut self.row;
        let update = row.get_str("operationType") == Ok("update");
        let before = matches!(
            row.get_str("operationType"),
            Ok("update" | "replace" | "delete")
        );
        let mut pre = None;
        let want_pre = before && options.before != "off";
        if want_pre || self.delta.is_some() {
            let at = row.get_timestamp("clusterTime").map_err(|_| malformed())?;
            pre = tx.log_image(self.uuid.as_ref().ok_or_else(malformed)?, at, self.index)?;
            if want_pre && pre.is_none() && options.before == "required" {
                return unavailable(row, false);
            }
        }
        if update && options.full != "default" {
            let full = if options.full == "updateLookup" {
                let ns = row.get_document("ns").map_err(|_| malformed())?;
                let db = ns.get_str("db").map_err(|_| malformed())?;
                let name = ns.get_str("coll").map_err(|_| malformed())?;
                let key = row.get_document("documentKey").map_err(|_| malformed())?;
                tx.log_lookup(
                    db,
                    name,
                    self.uuid.as_ref().ok_or_else(malformed)?,
                    key.get("_id").ok_or_else(malformed)?,
                )?
            } else if let Some(old) = &pre {
                let delta = self.delta.as_ref().ok_or_else(malformed)?;
                Some(crate::document::apply_ops::replay_delta(
                    old.clone(),
                    delta,
                )?)
            } else if options.full == "required" {
                return unavailable(row, true);
            } else {
                None
            };
            row.insert("fullDocument", full);
        }
        if want_pre {
            row.insert("fullDocumentBeforeChange", pre);
        }
        Ok(())
    }
}
