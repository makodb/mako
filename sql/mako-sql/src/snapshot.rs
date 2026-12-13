//! Snapshot identity without retaining a source transaction between backup steps.
use super::{ReadStamp, Session, View};
use crate::kv::Failure;
use std::sync::Arc;
use turso_core::storage::logical::SnapshotIdentity;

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
