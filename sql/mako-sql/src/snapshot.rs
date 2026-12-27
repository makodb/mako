//! Snapshot identity without retaining a source transaction between backup steps.
use super::{ReadStamp, Session, Source, State, View};
use crate::kv::{kv_error, Failure, Reader, Writer};
use mako_kv::{CatalogAlias, CatalogPublication};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use turso_core::storage::logical::{CatalogChange, CatalogChanges, SnapshotIdentity};

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Key {
    Captured(mako_kv::CatalogSnapshot),
    // A completed view may include its original writer's committed overlay.
    // Used when no physical publication receipt can certify the committed
    // overlay. It can transfer only through an exact retained-alias successor.
    Retained(ReadStamp),
}

/// Immutable image identities, indexed by aliases of their sole owning
/// transaction. Active writers store the base identity, excluding private edits.
pub(crate) type Images = BTreeMap<u64, Key>;

fn base_key(writer: &mut Writer, alias: &CatalogAlias) -> mako_kv::Result<Key> {
    if let Some(key) = writer.images.get(&alias.serial()) {
        return Ok(key.clone());
    }
    let key = Key::Captured(writer.session.catalog_snapshot(alias)?);
    writer.images.insert(alias.serial(), key.clone());
    Ok(key)
}

pub(super) fn prepare_retention(state: &mut State) -> turso_core::Result<()> {
    let Source::Active(writer) = &mut state.source else {
        return Ok(());
    };
    for alias in state
        .catalogs
        .values()
        .filter_map(|catalog| catalog.alias.as_ref())
    {
        if let Err(error) = base_key(writer, alias) {
            state.error(&error);
            return Err(kv_error(error));
        }
    }
    Ok(())
}

pub(super) fn inherit_images(state: &State, writer: &mut Writer, aliases: &[(u64, CatalogAlias)]) {
    let Source::Retained(reader) = &state.source else {
        return;
    };
    for (id, alias) in aliases {
        let old = state.catalogs[id].alias.as_ref().expect("inherited alias");
        let image = reader
            .images
            .get(&old.serial())
            .expect("retained image identity");
        writer.images.insert(alias.serial(), image.clone());
    }
}

pub(crate) struct Snapshot {
    backend: Arc<dyn mako_kv::Backend>,
    key: Key,
}

impl SnapshotIdentity for Snapshot {
    fn same(&self, other: &dyn SnapshotIdentity) -> bool {
        (other as &dyn std::any::Any)
            .downcast_ref::<Self>()
            .is_some_and(|other| {
                Arc::ptr_eq(&self.backend, &other.backend) && self.key == other.key
            })
    }
}

impl Session {
    pub(crate) fn snapshot_in_view(
        &self,
        view: &mut View<'_>,
        database: mako_sql_storage::Database,
        stamp: &ReadStamp,
    ) -> mako_sql_storage::Result<Snapshot, Failure> {
        // Retained overlays still require an authorized read. A cached token
        // cannot establish that the original participant leases remain valid.
        database.page_size(view)?;
        let key = match view {
            View::Active(writer) => {
                if writer.is_modified(Some(&stamp.alias)) {
                    return Err(mako_sql_storage::Error::Invalid(
                        "snapshot identity excludes private writes",
                    ));
                }
                base_key(writer, &stamp.alias)
                    .map_err(|error| mako_sql_storage::Error::Backend(Failure::Kv(error)))?
            }
            View::Retained(reader) => reader.images[&stamp.alias.serial()].clone(),
        };
        Ok(Snapshot {
            backend: self.database.backend.clone(),
            key,
        })
    }
}

#[derive(Default)]
pub(super) struct Changes {
    // One chain per live backup, bounded independently of the commit count.
    history: Mutex<History>,
}
#[derive(Default)]
struct History {
    chain: Option<(Key, Key)>,
    restart: bool,
}
impl Changes {
    pub(super) fn restart(&self) {
        let mut history = self.history.lock().expect("backup changes");
        history.chain = None;
        history.restart = true;
    }
}
pub(super) struct Tracker {
    pub backend: Arc<dyn mako_kv::Backend>,
    pub changes: Arc<Changes>,
}
impl CatalogChanges for Tracker {
    fn advance(
        &mut self,
        previous: &dyn SnapshotIdentity,
        current: &dyn SnapshotIdentity,
    ) -> CatalogChange {
        let history = std::mem::take(&mut *self.changes.history.lock().expect("backup changes"));
        if history.restart {
            return CatalogChange::Restart;
        }
        if previous.same(current) {
            return CatalogChange::Unchanged;
        }
        let token = |snapshot: &dyn SnapshotIdentity| {
            let snapshot = (snapshot as &dyn std::any::Any).downcast_ref::<Snapshot>()?;
            if !Arc::ptr_eq(&snapshot.backend, &self.backend) {
                return None;
            }
            Some(snapshot.key.clone())
        };
        match (history.chain, token(previous), token(current)) {
            (Some((before, after)), Some(previous), Some(current))
                if before == previous && after == current =>
            {
                CatalogChange::Local
            }
            _ => CatalogChange::Restart,
        }
    }
}

pub(super) struct Publication {
    observers: Vec<Arc<Changes>>,
    receipt: Option<Arc<dyn CatalogPublication>>,
    alias: CatalogAlias,
    before: Option<Key>,
    modified: bool,
}
impl Publication {
    pub fn complete(self, committed: bool, reader: Option<&mut Reader>, generation: u64) {
        if !committed {
            return;
        }
        // A proof failure cannot change an already known commit outcome. A
        // retained reader still proves its original image plus its own writes;
        // give that image a local identity if no physical receipt is available.
        let mut after = self
            .receipt
            .as_ref()
            .and_then(|receipt| receipt.committed().ok().flatten())
            .map(Key::Captured);
        if let Some(reader) = reader {
            let key = if self.modified {
                after.unwrap_or_else(|| {
                    Key::Retained(ReadStamp {
                        alias: self.alias.clone(),
                        generation,
                        staged_generation: reader.session.generation(),
                        retained: true,
                    })
                })
            } else {
                reader.images[&self.alias.serial()].clone()
            };
            reader.images.insert(self.alias.serial(), key.clone());
            after = Some(key);
        }
        let link = self.before.zip(after);
        for observer in self.observers {
            let mut history = observer.history.lock().expect("backup changes");
            if history.restart {
                continue;
            }
            history.chain = match (&history.chain, &link) {
                (Some((first, previous)), Some((before, after))) if previous == before => {
                    Some((first.clone(), after.clone()))
                }
                (_, link) => link.clone(),
            };
        }
    }
}

/// WAL rollback invalidates backup progress even if the final values match the
/// captured image. Keep this separate from publication identity and do not
/// notify backups of other catalogs or transactions that never wrote storage.
pub(super) fn rollback_observers(state: &State) -> Vec<Arc<Changes>> {
    let Source::Active(writer) = &state.source else {
        return Vec::new();
    };
    state
        .catalogs
        .values()
        .filter(|catalog| {
            catalog.sql_write
                && catalog.journal.effective.unwrap_or(catalog.journal.cached)
                    == super::JournalPolicy::Wal
                && catalog
                    .alias
                    .as_ref()
                    .is_some_and(|alias| writer.is_modified(Some(alias)))
        })
        .flat_map(|catalog| {
            catalog
                .observers
                .iter()
                .filter_map(std::sync::Weak::upgrade)
        })
        .collect()
}

pub(super) fn track_publications(
    state: &mut State,
    keep: bool,
) -> turso_core::Result<Vec<Publication>> {
    let Source::Active(writer) = &mut state.source else {
        return Ok(Vec::new());
    };
    let mut publications = Vec::new();
    for catalog in state
        .catalogs
        .values_mut()
        .filter(|catalog| catalog.sql_write)
    {
        let observers: Vec<_> = catalog
            .observers
            .iter()
            .filter_map(std::sync::Weak::upgrade)
            .collect();
        catalog
            .observers
            .retain(|observer| observer.strong_count() != 0);
        if observers.is_empty() && !keep {
            continue;
        }
        let Some(alias) = &catalog.alias else {
            continue;
        };
        let receipt = match writer.session.track_catalog_publication(alias) {
            Ok(receipt) => receipt,
            Err(error) => {
                state.error(&error);
                return Err(kv_error(error));
            }
        };
        let before = writer.images.get(&alias.serial()).cloned().or_else(|| {
            receipt
                .as_ref()
                .map(|receipt| Key::Captured(receipt.base().clone()))
        });
        publications.push(Publication {
            observers,
            receipt,
            before,
            alias: alias.clone(),
            modified: writer.is_modified(Some(alias)),
        });
    }
    Ok(publications)
}
