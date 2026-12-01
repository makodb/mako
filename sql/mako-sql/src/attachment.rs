//! Prepare a committed schema without changing the parent's SQL transaction.
use super::*;
use mako_sql_storage::{Record, Seek};

const MAX_CATALOG_HANDLES: usize = 128;
const MAX_SCHEMA_RECORDS: usize = 65_536;
const MAX_SCHEMA_BYTES: usize = 64 * 1024 * 1024;

struct PendingAttachment {
    owner: Session,
    schema: logical::AttachmentSchema,
    catalog: CatalogState,
}

impl logical::Attachment for PendingAttachment {
    fn schema(&self) -> &logical::AttachmentSchema {
        &self.schema
    }

    fn publish(self: Box<Self>) -> Result<Arc<dyn logical::Catalog>> {
        let mut state = self.owner.lock_state()?;
        state.healthy()?;
        if state.catalogs.len() >= MAX_CATALOG_HANDLES {
            return Err(LimboError::TooBig);
        }
        if let Some(member) = &self.catalog.journal.membership {
            member.lease.check().map_err(|error| {
                state.error(&error);
                kv_error(error)
            })?;
        }
        let id = state
            .next_catalog
            .checked_add(1)
            .ok_or_else(|| LimboError::InternalError("SQL catalog identities exhausted".into()))?;
        let binding = self.catalog.binding.expect("prepared catalog definition");
        let handle = Arc::new(Session {
            database: Database {
                backend: self.owner.database.backend.clone(),
                table: binding.table,
                catalog: binding.catalog,
                catalog_names: self.owner.database.catalog_names.clone(),
            },
            state: self.owner.state.clone(),
            catalog_id: id,
            readonly: self.owner.readonly,
        });
        state.next_catalog = id;
        state.catalogs.insert(id, self.catalog);
        Ok(handle)
    }
}

impl Session {
    pub(super) fn prepare_catalog_attachment(
        &self,
        name: &str,
    ) -> Result<Box<dyn logical::Attachment>> {
        {
            let mut state = self.lock_state()?;
            state.healthy()?;
            if state.catalogs.len() >= MAX_CATALOG_HANDLES {
                return Err(LimboError::TooBig);
            }
        }
        let binding = self
            .database
            .catalog_names
            .get(name)
            .copied()
            .ok_or_else(|| {
                LimboError::InvalidArgument(format!("unknown configured SQL catalog: {name}"))
            })?;
        let database = Database {
            backend: self.database.backend.clone(),
            table: binding.table,
            catalog: binding.catalog,
            catalog_names: self.database.catalog_names.clone(),
        };
        let mut writer = database.begin_alias_storage().map_err(|error| {
            self.state.lock().expect("SQL session").error(&error);
            kv_error(error)
        })?;
        let prepared = (|| -> mako_sql_storage::Result<_, Failure> {
            use mako_sql_storage::Error as E;
            let catalog = database.catalog;
            let policy = catalog.journal_policy(&mut writer)?;
            let mut format = FormatState::default();
            format.observe(catalog.page_size(&mut writer)?);
            let cookie = catalog.read_cookie(&mut writer, Cookie::SchemaVersion as u32)?;
            let encoding = catalog.read_cookie(&mut writer, Cookie::DatabaseTextEncoding as u32)?;
            if encoding != 1 {
                return Err(E::Corrupt("logical schema text encoding"));
            }
            let tree = catalog.catalog();
            if tree.kind(&mut writer)? != Kind::Table {
                return Err(E::Corrupt("logical schema tree kind"));
            }
            let mut records = Vec::new();
            let mut bytes = 0usize;
            let mut next = tree.first(&mut writer)?;
            while let Some(Record { key, value }) = next {
                mako_sql_storage::decode_rowid::<Failure>(&key)?;
                bytes = bytes
                    .checked_add(value.len())
                    .ok_or(E::Limit("schema bytes"))?;
                if bytes > MAX_SCHEMA_BYTES || records.len() >= MAX_SCHEMA_RECORDS {
                    return Err(E::Limit("attachment schema"));
                }
                records.push(value);
                next = tree.seek(&mut writer, &key, Seek::Gt, |left, right| {
                    crate::record::compare(left, right, None)
                })?;
            }
            let membership = if policy == JournalPolicy::Wal {
                Some(Membership {
                    lease: writer
                        .export_connection()
                        .map_err(|error| E::Backend(Failure::Kv(error)))?,
                    source: writer.session.id(),
                })
            } else {
                None
            };
            Ok((policy, format, cookie, records, membership))
        })();
        let (policy, format, cookie, records, membership) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                let mut state = self.state.lock().expect("SQL session");
                return Err(self.cancel_candidate(&mut state, writer, error));
            }
        };
        let id = writer.session.id();
        // This is the probe's own read-only attempt. The parent State.source
        // and its marks, aliases, private effects and allocator stay untouched.
        writer.session.commit().map_err(|error| {
            let error = error.with_transaction(id);
            self.state.lock().expect("SQL session").error(&error);
            kv_error(error)
        })?;
        Ok(Box::new(PendingAttachment {
            owner: self.clone(),
            schema: logical::AttachmentSchema {
                cookie,
                records,
                readonly: self.readonly,
            },
            catalog: CatalogState {
                binding: Some(binding),
                format,
                journal: JournalState {
                    cached: policy,
                    membership,
                    schema_seen: true,
                    ..JournalState::default()
                },
                ..CatalogState::default()
            },
        }))
    }

    pub(super) fn detach_catalog(&self) -> Result<()> {
        let mut state = self.lock_state()?;
        state.healthy()?;
        if self.catalog_id == 0 {
            return Err(LimboError::InvalidArgument(
                "cannot detach main SQL catalog".into(),
            ));
        }
        if state.catalog(self.catalog_id).alias.is_some() {
            return Err(LimboError::Busy);
        }
        state.catalogs.remove(&self.catalog_id);
        Ok(())
    }
}
