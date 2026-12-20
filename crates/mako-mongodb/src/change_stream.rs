//! Single-member change streams. A cursor retains its current transaction
//! and progress token. Each page reads a fresh committed log snapshot, then
//! releases it before waiting for a capped-collection notification.
use crate::{
    aggregate::Pipeline,
    cursor_batch::Budget,
    error::{Error, Result},
    storage::DocumentTransaction,
};
use bson::{doc, Bson, Document, Timestamp};
use event::{Event, Frame};
use std::collections::VecDeque;

mod description;
mod event;
mod split;
mod token;

fn malformed() -> Error {
    Error::new(
        280,
        "ChangeStreamFatalError",
        "Invalid record in the change stream operation log",
    )
}
fn fatal(message: &str) -> Error {
    Error::new(280, "ChangeStreamFatalError", message)
        .with_details(doc! {"errorLabels":["NonResumableChangeStreamError"]})
}
fn missing() -> Error {
    fatal("cannot resume stream, the resume token was not found")
}
fn successor(t: Timestamp) -> Timestamp {
    let (increment, carry) = t.increment.overflowing_add(1);
    Timestamp {
        time: t.time.saturating_add(u32::from(carry)),
        increment,
    }
}

pub(crate) fn misplaced() -> Error {
    Error::new(
        40602,
        "Location40602",
        "$_internalChangeStreamOplogMatch is only valid as the first stage in a pipeline",
    )
}

struct Options {
    db: String,
    collection: Option<String>,
    cluster: bool,
    expanded: bool,
    raw: bool,
    full: String,
    before: String,
}

impl Options {
    fn parse(db: &str, collection: Option<&str>, o: &Document) -> Result<Self> {
        let flag = |name: &str| o.get_bool(name) == Ok(true);
        let cluster = flag("allChangesForCluster");
        if cluster && (db != "admin" || collection.is_some()) {
            let ns = collection.map_or_else(
                || format!("{db}.$cmd.aggregate"),
                |name| format!("{db}.{name}"),
            );
            return Err(Error::new(72,"InvalidOptions",format!("A $changeStream with 'allChangesForCluster:true' may only be opened on the 'admin' database, and with no collection name; found {ns}")));
        }
        if !cluster
            && (matches!(db, "admin" | "local") || db == "config" && !flag("allowToRunOnConfigDB"))
        {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("$changeStream may not be opened on the internal {db} database"),
            ));
        }
        if let Some(name) = collection.filter(|n| n.starts_with("system.")) {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("$changeStream may not be opened on the internal {db}.{name} collection"),
            ));
        }
        Ok(Self {
            db: db.into(),
            collection: collection.map(str::to_owned),
            cluster,
            expanded: flag("showExpandedEvents"),
            raw: flag("showRawUpdateDescription"),
            full: o.get_str("fullDocument").unwrap_or("default").into(),
            before: o
                .get_str("fullDocumentBeforeChange")
                .unwrap_or("off")
                .into(),
        })
    }

    fn matches(&self, db: &str, name: Option<&str>) -> bool {
        if self.cluster {
            if matches!(db, "admin" | "local" | "config") {
                return false;
            }
        } else if db != self.db {
            return false;
        }
        if name.is_some_and(|n| n.starts_with("system.")) {
            return false;
        }
        self.collection.as_deref().is_none_or(|s| Some(s) == name)
    }
}

pub(crate) fn stages(values: &[Bson], strict: bool) -> Result<&[Bson]> {
    for (i, stage) in values.iter().enumerate() {
        let document = stage.as_document().expect("validated envelope");
        let name = document
            .keys()
            .next()
            .and_then(bson::FieldName::as_str)
            .ok_or_else(malformed)?;
        match name {
            "$match" | "$project" | "$set" | "$addFields" | "$replaceRoot" | "$replaceWith"
            | "$unset" | "$redact" => (),
            "$changeStream" => return Err(misplaced()),
            crate::deployment_stage::SPLIT => {
                crate::deployment_stage::parse(name, &document[name], strict)?;
                if i + 1 != values.len() {
                    return Err(Error::new(
                        7182802,
                        "Location7182802",
                        "$changeStreamSplitLargeEvent must be the last stage in the pipeline",
                    ));
                }
                return Ok(&values[..i]);
            }
            _ => {
                let stage = if name == "$count" { "$group" } else { name };
                return Err(Error::new(
                    20,
                    "IllegalOperation",
                    format!("{stage} is not permitted in a $changeStream pipeline"),
                ));
            }
        }
    }
    Ok(values)
}

pub(crate) struct Stream {
    pub(crate) id: [u8; 12],
    options: Options,
    pipeline: Pipeline,
    next: Timestamp,
    token_at: Timestamp,
    pub(crate) token: Document,
    seeking: bool,
    frame: Option<Frame>,
    events: VecDeque<Event>,
    split: bool,
    resume_fragment: Option<String>,
    parts: VecDeque<split::Part>,
    ended: bool,
}

impl Stream {
    pub(crate) fn open(
        tx: &mut DocumentTransaction<'_>,
        db: &str,
        collection: Option<&str>,
        options: &Document,
        pipeline: Pipeline,
        split: bool,
    ) -> Result<Self> {
        let settings = Options::parse(db, collection, options)?;
        let (id, head) = tx.log_head()?;
        let start = token::Start::parse(options, head)?;
        let resume_fragment = token::parent(&start.token);
        if resume_fragment.is_some() && !split {
            return Err(fatal("To resume from a split event, the $changeStream pipeline must include a $changeStreamSplitLargeEvent stage"));
        }
        Ok(Self {
            id,
            options: settings,
            pipeline,
            next: start.at,
            token_at: start.at,
            token: start.token,
            seeking: start.event,
            frame: None,
            events: VecDeque::new(),
            split,
            resume_fragment,
            parts: VecDeque::new(),
            ended: false,
        })
    }

    fn transform(&mut self, tx: &mut DocumentTransaction<'_>, mut event: Event) -> Result<()> {
        if self.seeking {
            if self.token.get("_data") == event.token.get("_data") {
                self.seeking = false;
                return Ok(());
            }
            if self.resume_fragment.as_deref() != event.token.get_str("_data").ok() {
                return Ok(());
            }
        }
        if event.invalid {
            self.ended = true;
        }
        event.images(tx, &self.options)?;
        let Some(row) = self.pipeline.transform_change(event.row)? else {
            return Ok(());
        };
        let id = row
            .get("_id")
            .map(|v| v.materialize(crate::MAX_BSON_BYTES))
            .transpose()?;
        if id.as_ref().and_then(Bson::as_document) != Some(&event.token) {
            return Err(fatal("Encountered an event whose _id field, which contains the resume token, was modified by the pipeline. Modifying the _id field of an event makes it impossible to resume the stream."));
        }
        self.parts = split::parts(row, event.token, self.split)?;
        if self.seeking {
            while let Some(part) = self.parts.pop_front() {
                if part.token.get("_data") == self.token.get("_data") {
                    self.seeking = false;
                    break;
                }
            }
            if self.seeking {
                return Err(missing());
            }
        }
        Ok(())
    }

    pub(crate) fn page(
        &mut self,
        tx: &mut DocumentTransaction<'_>,
        limit: usize,
        first: bool,
    ) -> Result<(Vec<Document>, bool)> {
        if limit == 0 {
            return Ok((Vec::new(), true));
        }
        let mut batch = Vec::new();
        let mut budget = Budget::aggregate(first);
        let mut entries = Vec::new().into_iter();
        let mut more = true;
        while batch.len() < limit {
            crate::session_cache::check_interrupt()?;
            if let Some(part) = self.parts.front() {
                let bytes = part.value.bytes();
                if !budget.accepts(bytes.saturating_add(part.token_bytes)) {
                    break;
                }
                let part = self.parts.pop_front().unwrap();
                let Bson::Document(row) = part
                    .value
                    .materialize(crate::expression::MAX_RESULT_BYTES)?
                else {
                    return Err(malformed());
                };
                budget.push(bytes);
                self.token = part.token;
                self.token_at = self.frame.as_ref().expect("event in frame").at;
                batch.push(row);
            } else if self.ended {
                return Ok((batch, false));
            } else if let Some(event) = self.events.pop_front() {
                self.transform(tx, event)?;
            } else if let Some(frame) = &mut self.frame {
                if !frame.next(&self.options, &mut self.events)? {
                    if self.seeking {
                        return Err(missing());
                    }
                    if frame.at > self.token_at {
                        self.token = token::water(frame.at);
                        self.token_at = frame.at;
                    }
                    self.frame = None;
                }
            } else if let Some(entry) = entries.next() {
                let frame = Frame::new(entry)?;
                if self.seeking && frame.at > self.token_at {
                    return Err(missing());
                }
                self.next = successor(frame.at);
                self.frame = Some(frame);
            } else if more {
                let (rows, has_more) = tx.log_read(&self.id, self.next)?;
                entries = rows.into_iter();
                more = has_more;
            } else {
                break;
            };
        }
        Ok((batch, true))
    }
}
