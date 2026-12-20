//! Standalone dbHash. Read the catalog and the records at the same
//! committed position, including the collection UUIDs used in the reply.
use super::{Store, Tree, Worker};
use crate::{
    error::{Error, Result},
    index_bounds::Bounds,
    md5::Md5,
    read_metadata,
};
use bson::{doc, Bson, Document};
use std::{collections::BTreeSet, time::Instant};

impl Store {
    pub(crate) fn database_hash(
        &self,
        worker: &mut Worker,
        command: &Document,
        raw: Option<&[u8]>,
    ) -> Result<Document> {
        if command.get_bool("apiStrict") == Ok(true) {
            return Err(Error::new(323, "APIStrictError", "Provided apiStrict:true, but the command dbHash is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api."));
        }
        if crate::distinct::help_requested(command)? {
            return Ok(doc! {"help":"help for: dbHash no help defined","ok":1.0});
        }
        let started = Instant::now();
        let deadline = read_metadata::deadline(command)?;
        read_metadata::local_concern(command, "dbHash", raw)?;
        if command.contains_key("writeConcern") {
            return Err(Error::new(
                72,
                "InvalidOptions",
                "Command does not support writeConcern",
            ));
        }
        let database = command
            .get_str("$db")
            .map_err(|_| Error::bad_value("invalid database name"))?;
        let mut selected = BTreeSet::new();
        // The legacy command only interprets this option when it is an array.
        if let Ok(values) = command.get_array("collections") {
            for value in values {
                selected.insert(
                    value.as_string_bytes().ok_or_else(|| {
                        Error::bad_value("collections entries have to be strings")
                    })?,
                );
            }
        }
        crate::operation::set_deadline(deadline);
        let mut hashes = Document::new();
        let mut capped = Vec::new();
        let mut uuids = Document::new();
        let mut total = Md5::new();
        self.read_transaction(worker, |tx| {
            tx.visit_collections(database, |tx, name, metadata| {
                read_metadata::check_deadline(deadline)?;
                // dbHash excludes unreplicated namespaces, even on a
                // standalone server when the database itself is local.
                if database == "local"
                    || name == crate::profiler::COLLECTION
                    || (!selected.is_empty() && !selected.contains(name.as_bytes()))
                {
                    return Ok(());
                }
                if metadata.capped() {
                    capped.push(Bson::String(name.to_owned()));
                }
                let mut hash = Md5::new();
                if metadata.capped() {
                    // Capped hashes follow the record store, including after
                    // wraparound. A clustered store already orders by _id.
                    let mut progress = Ok(());
                    tx.visit_natural(&metadata, None, false, |_, bytes| {
                        progress = read_metadata::check_deadline(deadline);
                        hash.update(bytes);
                        progress.is_ok()
                    })?;
                    progress?;
                } else {
                    let mut tree = Tree::primary(&mut tx.inner, tx.table, &metadata, true)?;
                    tree.visit_records(&Bounds::all(), true, |bytes| {
                        read_metadata::check_deadline(deadline)?;
                        hash.update(bytes.expect("requested the full record"));
                        Ok(true)
                    })?;
                }
                // Catalog iteration is in collection name order. MongoDB hashes
                // the sequence of lowercase hex strings for the database.
                let hex = hash.hex();
                total.update(hex.as_bytes());
                hashes.insert(name, hex);
                uuids.insert(name, metadata.uuid);
                Ok(())
            })
        })?;
        read_metadata::check_deadline(deadline)?;
        Ok(doc! {
            "host": crate::operation::registry()?.host(),
            "collections": hashes,
            "capped": Bson::Array(capped),
            "uuids": uuids,
            "md5": total.hex(),
            "timeMillis": started.elapsed().as_millis().min(i32::MAX as u128) as i32,
            "ok": 1.0,
        })
    }
}
