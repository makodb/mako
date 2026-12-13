//! Snapshot identity without retaining a source transaction between backup steps.
use super::{ReadStamp, Session, Source, State, View};
use crate::kv::{kv_error, Failure};
use mako_kv::{CatalogPublication, CatalogSnapshot};
use std::sync::{Arc, Mutex};
use turso_core::storage::logical::{CatalogChanges, SnapshotIdentity};

#[derive(PartialEq, Eq)]
enum Key {
    Captured(mako_kv::CatalogSnapshot),
    // A completed view may include its original writer's committed overlay.
    // Its exact local identity remains useful while the caller holds that view;
    // do not claim equivalence with a newly captured native base.
    Retained(ReadStamp),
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
                Key::Captured(
                    writer
                        .session
                        .catalog_snapshot(&stamp.alias)
                        .map_err(|error| mako_sql_storage::Error::Backend(Failure::Kv(error)))?,
                )
            }
            View::Retained(_) => Key::Retained(stamp.clone()),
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
    chain: Mutex<Option<(CatalogSnapshot, CatalogSnapshot)>>,
}
pub(super) struct Tracker {
    pub backend: Arc<dyn mako_kv::Backend>,
    pub changes: Arc<Changes>,
}
impl CatalogChanges for Tracker {
    fn advance(&mut self, previous: &dyn SnapshotIdentity, current: &dyn SnapshotIdentity) -> bool {
        let chain = self.changes.chain.lock().expect("backup changes").take();
        let token = |snapshot: &dyn SnapshotIdentity| {
            let snapshot = (snapshot as &dyn std::any::Any).downcast_ref::<Snapshot>()?;
            if !Arc::ptr_eq(&snapshot.backend, &self.backend) {
                return None;
            }
            match &snapshot.key {
                Key::Captured(key) => Some(key.clone()),
                Key::Retained(_) => None,
            }
        };
        match (chain, token(previous), token(current)) {
            (Some((before, after)), Some(previous), Some(current)) => {
                before == previous && after == current
            }
            _ => false,
        }
    }
}

pub(super) struct Publication {
    observers: Vec<Arc<Changes>>,
    receipt: Option<Arc<dyn CatalogPublication>>,
}
impl Publication {
    pub fn complete(self, committed: bool) {
        if !committed {
            return;
        }
        // A proof failure cannot change an already known commit outcome.
        // It merely forces the backup to restart from its next certified view.
        let link = self.receipt.as_ref().and_then(|receipt| {
            receipt
                .committed()
                .ok()
                .flatten()
                .map(|after| (receipt.base().clone(), after))
        });
        for observer in self.observers {
            let mut chain = observer.chain.lock().expect("backup changes");
            *chain = match (&*chain, &link) {
                (Some((first, previous)), Some((before, after))) if previous == before => {
                    Some((first.clone(), after.clone()))
                }
                (_, link) => link.clone(),
            };
        }
    }
}

pub(super) fn track_publications(state: &mut State) -> turso_core::Result<Vec<Publication>> {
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
        if observers.is_empty() {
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
        publications.push(Publication { observers, receipt });
    }
    Ok(publications)
}
