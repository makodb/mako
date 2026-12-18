//! Prepare a committed schema without changing the parent's SQL transaction.
use super::*;
use mako_sql_storage::{Record, Seek};

/// Persistent transaction authority for a connection whose main database
/// uses private storage. It never enrolls the first attached catalog as main.
pub struct AttachmentOwner(Arc<Session>);

impl AttachmentOwner {
    pub fn new(database: Database, readonly: bool) -> Self {
        Self(Arc::new(Session {
            database,
            state: Arc::new(Mutex::new(State {
                attachments_readonly: readonly,
                catalogs: BTreeMap::from([(0, CatalogState::default())]),
                ..State::default()
            })),
            catalog_id: 0,
            readonly,
        }))
    }

    pub fn database(&self) -> &Database {
        &self.0.database
    }

    pub fn last_storage_error(&self) -> Option<mako_kv::Error> {
        self.0.state.lock().expect("SQL session").last_error.clone()
    }

    pub fn prepare(
        &self,
        database: &Database,
        readonly: bool,
    ) -> Result<logical::PrivateAttachment> {
        if !Arc::ptr_eq(&self.0.database.backend, &database.backend) {
            return Err(LimboError::InvalidArgument(
                "attached catalogs must share the original backend handle".into(),
            ));
        }
        let binding = CatalogBinding {
            table: database.table,
            catalog: database.catalog,
        };
        Ok(logical::PrivateAttachment {
            owner: self.0.clone(),
            pending: self.0.prepare_binding(binding, readonly),
        })
    }
}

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
            readonly: self.catalog.readonly,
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
        readonly: bool,
    ) -> Result<Box<dyn logical::Attachment>> {
        let binding = self
            .database
            .catalog_names
            .get(name)
            .copied()
            .ok_or_else(|| {
                LimboError::InvalidArgument(format!("unknown configured SQL catalog: {name}"))
            })?;
        self.prepare_binding(binding, readonly)
    }

    fn prepare_binding(
        &self,
        binding: CatalogBinding,
        readonly: bool,
    ) -> Result<Box<dyn logical::Attachment>> {
        let readonly = {
            let mut state = self.lock_state()?;
            state.healthy()?;
            if state.catalogs.len() >= MAX_CATALOG_HANDLES {
                return Err(LimboError::TooBig);
            }
            readonly || state.attachments_readonly
        };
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
            format.observe_storage(catalog, &mut writer)?;
            let (cookie, records) = read_schema_records(&mut writer, catalog)?;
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
                readonly,
            },
            catalog: CatalogState {
                readonly,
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

    pub(super) fn prepare_catalog_schema(&self) -> Result<logical::AttachmentSchema> {
        // Keep catalog selection serialized with the parent's operations while
        // deciding whether it owns a data view. The frontend cannot infer this
        // from SQL transaction state: a journal request can also capture one.
        let mut state = self.lock_state()?;
        state.healthy()?;
        let (cookie, records) = if state.catalog(self.catalog_id).alias.is_some() {
            self.select_catalog(&mut state)?;
            let result = match &mut state.source {
                Source::Active(writer) => read_schema_records(writer, self.database.catalog),
                Source::Retained(reader) => read_schema_records(reader, self.database.catalog),
                Source::Empty => unreachable!("captured catalog has a source"),
            };
            result.map_err(|error| {
                state.storage_error(&error);
                sql_error(error)
            })?
        } else {
            let mut writer = self.database.begin_alias_storage().map_err(|error| {
                state.error(&error);
                kv_error(error)
            })?;
            let schema = match read_schema_records(&mut writer, self.database.catalog) {
                Ok(schema) => schema,
                Err(error) => return Err(self.cancel_candidate(&mut state, writer, error)),
            };
            let id = writer.session.id();
            writer.session.commit().map_err(|error| {
                let error = error.with_transaction(id);
                state.error(&error);
                kv_error(error)
            })?;
            schema
        };
        Ok(logical::AttachmentSchema {
            cookie,
            records,
            readonly: self.readonly,
        })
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

fn read_schema_records<R: mako_sql_storage::Read<Error = Failure>>(
    reader: &mut R,
    catalog: Catalog,
) -> mako_sql_storage::Result<(i64, Vec<Vec<u8>>), Failure> {
    use mako_sql_storage::Error as E;
    let cookie = catalog.read_cookie(reader, Cookie::SchemaVersion as u32)?;
    let encoding = catalog.read_cookie(reader, Cookie::DatabaseTextEncoding as u32)?;
    if encoding != 1 {
        return Err(E::Corrupt("logical schema text encoding"));
    }
    let tree = catalog.catalog();
    if tree.kind(reader)? != Kind::Table {
        return Err(E::Corrupt("logical schema tree kind"));
    }
    let mut records = Vec::new();
    let mut bytes = 0usize;
    let mut next = tree.first(reader)?;
    while let Some(Record { key, value }) = next {
        mako_sql_storage::decode_rowid::<Failure>(&key)?;
        bytes = bytes
            .checked_add(value.len())
            .ok_or(E::Limit("schema bytes"))?;
        if bytes > MAX_SCHEMA_BYTES || records.len() >= MAX_SCHEMA_RECORDS {
            return Err(E::Limit("attachment schema"));
        }
        records.push(value);
        next = tree.seek(reader, &key, Seek::Gt, |left, right| {
            crate::record::compare(left, right, None)
        })?;
    }
    Ok((cookie, records))
}
