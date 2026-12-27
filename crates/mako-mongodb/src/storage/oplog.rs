//! Collection UUIDs in oplog commands. Resolve against the live epoch
//! while holding the same catalog transaction as the resulting DDL.
use super::*;
use crate::{authorization::access, collection_validation_options::Options, index_catalog::Target};
use bson::Uuid;

impl DocumentTransaction<'_> {
    pub(super) fn uuid_name(&mut self, db: &str, uuid: Uuid) -> Result<Option<String>> {
        match self.resolve_collection_name(db, &Target::Uuid(uuid)) {
            Err(e) if e.code == 26 => Ok(None),
            result => result,
        }
    }

    fn restore_rename(&mut self, db: &str, from: &str, to: &str) -> Result<()> {
        if from.starts_with("system.") || to.starts_with("system.") {
            return Err(Error::unsupported(
                "applyOps cannot rename a system collection",
            ));
        }
        let command = doc! {"renameCollection":format!("{db}.{from}"),"to":format!("{db}.{to}")};
        access::check_restore(db, "renameCollection", &command)?;
        self.rename_collection((db, from), (db, to), false)
    }

    pub(crate) fn restore_collection(
        &mut self,
        db: &str,
        name: &str,
        uuid: Uuid,
        options: &Options,
        context: &crate::expression::Context,
    ) -> Result<()> {
        if name.starts_with("system.") {
            return Err(Error::unsupported(
                "applyOps cannot assign a UUID to a system collection",
            ));
        }
        if uuid.bytes()[6] >> 4 != 4 || uuid.bytes()[8] >> 6 != 2 {
            return Err(Error::new(
                207,
                "InvalidUUID",
                format!("Invalid UUID in applyOps create command: {uuid}"),
            ));
        }
        let current = self.lookup_collection(db, name)?;
        if current.as_ref().is_some_and(|c| c.uuid == uuid) {
            return Ok(());
        }
        // UUIDs identify collections across databases. Never alias another
        // live collection or adopt a record awaiting background cleanup.
        let mut start = vec![0];
        let mut original = None;
        while let Some(database) = self.next_catalog_database(&start)? {
            crate::session_cache::check_interrupt()?;
            if let Some(collection) = self.uuid_name(&database, uuid)? {
                if database != db {
                    return Err(Error::unsupported(
                        "applyOps cannot restore a UUID from another database",
                    ));
                }
                original = Some(collection);
                break;
            }
            start = prefix_successor(&catalog_prefix(&database)?);
        }
        // Preserve a different collection that already occupies the target
        // name. A later create for its UUID can move it to the final name.
        if current.is_some() {
            let random = ObjectId::new().to_hex();
            let temporary = format!("tmp{}.create", &random[random.len() - 5..]);
            self.restore_rename(db, name, &temporary)?;
        }
        if let Some(original) = original {
            return self.restore_rename(db, &original, name);
        }
        self.create_validated_collection(db, name, options, context)?;
        let mut collection = self
            .metadata(db, name, false)?
            .ok_or_else(|| Error::new(26, "NamespaceNotFound", "collection does not exist"))?;
        collection.uuid = uuid;
        self.inner
            .put(self.table, &catalog_key(db, name)?, &collection.encode()?)?;
        Ok(())
    }

    pub(crate) fn restore_drop(&mut self, db: &str, uuid: Uuid) -> Result<()> {
        if let Some(name) = self.uuid_name(db, uuid)? {
            if name.starts_with("system.") {
                return Err(Error::unsupported(
                    "applyOps cannot drop a system collection by UUID",
                ));
            }
            access::check_restore(db, "drop", &doc! {"drop":&name})?;
            self.drop_collection(db, &name)?;
        }
        Ok(())
    }
}
