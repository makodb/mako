//! Apply one data entry to the current generation. The UUID check, read
//! of the pre-image, index maintenance and write share the same transaction.
use super::*;
use bson::{DateTime, Timestamp};

impl entry::Entry<'_> {
    pub(super) fn write(
        &self,
        ctx: &mut Context,
        body: &Document,
        options: Options,
    ) -> Result<bool> {
        let store = &ctx.engine.store;
        store.transaction(&mut ctx.worker, |tx| {
            self.write_tx(tx, body, options, &store.expression_context())
        })
    }

    fn write_tx(
        &self,
        tx: &mut crate::storage::DocumentTransaction<'_>,
        body: &Document,
        options: Options,
        context: &crate::expression::Context,
    ) -> Result<bool> {
        let db = self.db;
        let name = self.collection;
        tx.bypass_document_validation(options.bypass);
        crate::profiler::writable(db, name)?;
        if name.starts_with("system.") {
            return Err(Error::unsupported(
                "direct system collection writes through applyOps are not supported",
            ));
        }
        if tx.view_definition(db, name)?.is_some() {
            return Err(Error::new(
                166,
                "CommandNotSupportedOnView",
                format!("Namespace {db}.{name} is a view, not a collection"),
            ));
        }
        let identity = tx.collection_read_identity(db, name)?;
        if let Some(Bson::Binary(b)) = self.raw.get("ui") {
            if identity.is_none_or(|(_, uuid)| uuid.bytes().as_slice() != b.bytes) {
                return Ok(false);
            }
        }
        if identity.is_none() {
            if self.op == "d" {
                return Ok(true);
            }
            let mut message = format!(
                "cannot apply insert or update operation on a non-existent namespace {db}.{name}: "
            )
            .into_bytes();
            crate::bson_diagnostic::document(&mut message, self.raw)?;
            return Err(Error::from_bytes(26, "NamespaceNotFound", message));
        }
        match self.op {
            "i" => OplogEvent::Insert,
            "u" => OplogEvent::Update,
            _ => OplogEvent::Delete,
        }
        .record();
        let selector = if self.op == "u" {
            self.raw.get_document("o2").ok()
        } else {
            Some(body)
        };
        let Some(id) = selector.and_then(|o| o.get("_id")) else {
            return Err(self.no_id()?);
        };
        if self.op == "d" {
            if !tx.delete(db, name, id)? && options.secondary {
                OplogEvent::EmptyDelete.record();
            }
            return Ok(true);
        }
        let existing = tx.get(db, name, id)?;
        if self.op == "i" && existing.is_none() {
            tx.insert(db, name, body)?;
            return Ok(true);
        }
        let upsert = options.upsert || self.raw.get_bool("b") == Ok(true);
        let update = if self.op == "i" {
            if options.secondary {
                OplogEvent::InsertOnExisting.record();
            }
            Update::Replacement(body.clone())
        } else {
            if body.is_empty() && existing.is_some() {
                return Ok(true);
            }
            self.update(body, existing.as_ref(), context)?
        };
        if options.secondary && existing.is_none() && upsert && self.raw.get_bool("b") != Ok(true) {
            OplogEvent::UpdateOnMissing.record();
        }
        if let Update::Replacement(document) = &update {
            if existing.is_none() {
                if !upsert {
                    return Ok(false);
                }
                let mut new = doc! {"_id":id};
                new.extend(document.clone());
                tx.insert(db, name, &new)?;
                return Ok(true);
            }
            if document.get("_id").is_some_and(|v| v != id) {
                return Err(Error::new(
                    13596,
                    "Location13596",
                    "in Collection::updateDocument _id mismatch",
                ));
            }
        }
        crate::key::validate_id(id)?;
        let query = Query::parse_with_context(&doc! {"_id":id}, context, upsert)?;
        let change = match &existing {
            Some(old) => tx.evaluate_update(old, &query, &update, false, upsert)?,
            None if upsert => tx.evaluate_update(&doc! {"_id":id}, &query, &update, true, true)?,
            None => return Ok(false),
        };
        tx.find_modify_selected(db, name, existing, Some(change), upsert, false)?;
        Ok(true)
    }

    fn no_id(&self) -> Result<Error> {
        let operation = match self.op {
            "i" => "insert",
            "d" => "delete",
            _ => "update",
        };
        let mut entry = self.raw.clone();
        if !entry.contains_key("ts") {
            entry.insert(
                "ts",
                Timestamp {
                    time: 0,
                    increment: 0,
                },
            );
        }
        if !entry.contains_key("wall") {
            entry.insert("wall", DateTime::from_millis(0));
        }
        let mut msg = format!("Failed to apply {operation} due to missing _id: ").into_bytes();
        crate::bson_diagnostic::document(&mut msg, &doc! {"oplogEntry":entry})?;
        Ok(Error::from_bytes(4, "NoSuchKey", msg))
    }

    fn update(
        &self,
        body: &Document,
        existing: Option<&Document>,
        context: &crate::expression::Context,
    ) -> Result<Update> {
        if body.contains_key("_id") {
            return Ok(Update::Replacement(body.clone()));
        }
        let mut modifiers = body.clone();
        if let Some(version) = modifiers.remove("$v") {
            match crate::key::numeric_truncated_integer(&version)? {
                Some(1) => (),
                Some(2) => {
                    let field = body.get("diff");
                    let diff = field.and_then(Bson::as_document).ok_or_else(|| {
                        let kind = field.map_or("missing", bson_type_name);
                        let text = format!(
                            "Expected 'diff' field to be an object, instead got type: {kind}"
                        );
                        Error::new(4772601, "Location4772601", text)
                    })?;
                    let document = diff::apply(existing.cloned().unwrap_or_default(), diff)?;
                    return Ok(Update::Replacement(document));
                }
                _ => {
                    let mut text =
                        b"Expected _id field or $v field missing or $v:1/$v:2, but got: $v: "
                            .to_vec();
                    crate::bson_diagnostic::value(&mut text, &version)?;
                    return Err(Error::from_bytes(4772600, "Location4772600", text));
                }
            }
        }
        if let Some(first) = modifiers.keys().next() {
            if !first.as_bytes().starts_with(b"$") {
                let text=format!("Unknown modifier: {first}. Expected a valid update modifier or pipeline-style update specified as an array");
                return Err(Error::new(9, "FailedToParse", text));
            }
        } else {
            return Ok(Update::Replacement(existing.cloned().unwrap_or_default()));
        }
        Update::parse_with_context(&Bson::Document(modifiers), false, &[], context)
    }
}
