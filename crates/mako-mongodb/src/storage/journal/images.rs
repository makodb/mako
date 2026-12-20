//! Pre-images are clustered by (collection UUID, operation time, ordinal).
//! Their keys can be assigned only after the entire transaction has a
//! commit timestamp. Never publish images from an aborted participant.
use super::*;

const NAME: &str = "system.preimages";

fn image_key(uuid: &Bson, at: Timestamp, index: usize) -> Bson {
    doc! {"nsUUID":uuid,"ts":at,"applyOpsIndex":index as i64}.into()
}

impl Journal {
    pub(super) fn capture(&mut self, meta: &Collection, old: &Document) {
        if meta
            .options
            .contains_key(crate::collection_validation_options::IMAGES)
        {
            self.images.push((self.entries.len(), old.clone()));
        }
    }
}

impl DocumentTransaction<'_> {
    pub(in crate::storage) fn ensure_preimages(&mut self) -> Result<()> {
        if self.journal.term == 0 {
            return Ok(());
        }
        self.internal_write(|tx| {
            let mut options = crate::collection_validation_options::Options::default();
            options.field(
                &"clusteredIndex".into(),
                &Bson::Document(doc! {"key":{"_id":1},"unique":true}),
                "create",
            )?;
            tx.create_validated_collection(
                "config",
                NAME,
                &options,
                &crate::expression::Context::default(),
            )
        })
    }

    pub(super) fn store_images(
        &mut self,
        journal: &mut Journal,
        at: Timestamp,
        wall: DateTime,
    ) -> Result<()> {
        if journal.images.is_empty() {
            return Ok(());
        }
        self.internal_write(|tx| {
            for (i, old) in journal.images.drain(..) {
                let uuid = &journal.entries[i]["ui"];
                let id = image_key(uuid, at, i - journal.earlier.len());
                let record = doc! {"_id":id,"operationTime":wall,"preImage":old};
                tx.insert_with_limit("config", NAME, &record, crate::MAX_BSON_BYTES + 16 * 1024)?;
            }
            Ok(())
        })
    }

    pub(crate) fn log_image(
        &mut self,
        uuid: &Bson,
        at: Timestamp,
        index: u32,
    ) -> Result<Option<Document>> {
        let key = image_key(uuid, at, index as usize);
        let Some(mut record) = self.get("config", NAME, &key)? else {
            return Ok(None);
        };
        match record.remove("preImage") {
            Some(Bson::Document(pre)) => Ok(Some(pre)),
            _ => Err(Error::new(
                1,
                "InternalError",
                "Invalid change stream pre-image",
            )),
        }
    }

    // The pre-image can never satisfy a resume request after eviction of
    // its oplog entry. Remove both in the same native write.
    pub(in crate::storage) fn forget_images(&mut self, bytes: &[u8]) -> Result<()> {
        if self.catalog_entry("config", NAME)?.is_none() {
            return Ok(());
        }
        let entry = crate::codec::decode(bytes)?;
        let Ok(at) = entry.get_timestamp("ts") else {
            return Ok(());
        };
        self.internal_write(|tx| {
            let mut remove = |op: &Document, i: usize| -> Result<()> {
                if matches!(op.get_str("op"), Ok("u" | "d")) {
                    if let Some(uuid) = op.get("ui") {
                        tx.delete("config", NAME, &image_key(uuid, at, i))?;
                    }
                }
                Ok(())
            };
            if let Some(ops) = entry
                .get_document("o")
                .ok()
                .and_then(|o| o.get_array("applyOps").ok())
                .filter(|_| entry.get_str("op") == Ok("c"))
            {
                for (index, op) in ops.iter().enumerate() {
                    if let Some(row) = op.as_document() {
                        remove(row, index)?;
                    }
                }
                Ok(())
            } else {
                remove(&entry, 0)
            }
        })
    }
}
