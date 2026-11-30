use super::*;

pub(super) struct View {
    pub shared: Arc<Shared>,
    pub view: Arc<sto::OwnedReadView>,
}

impl View {
    fn table(&self, table: &api::Table) -> api::Result<u64> {
        let table = table
            .as_any()
            .downcast_ref::<Table>()
            .ok_or_else(|| api::Error::invalid("foreign table backend"))?;
        if !Arc::ptr_eq(&table.shared, &self.shared) {
            return Err(api::Error::invalid("foreign database table"));
        }
        Ok(table.id)
    }
}

impl api::OwnedReadViewBackend for View {
    fn check_lifetime(&self) -> api::Result<()> {
        self.view.check_lifetime().map_err(error)
    }

    fn read_view_facts(&self) -> api::Result<api::ReadViewCheck> {
        let facts = self.view.read_view_facts().map_err(error)?;
        Ok(api::ReadViewCheck {
            captured_generation: facts.captured_generation,
            current_generation: facts.current_generation,
            captured_epoch: facts.captured_epoch,
            current_epoch: facts.current_epoch,
            writers: facts.writers,
        })
    }

    fn get(&self, table: &api::Table, key: &[u8]) -> api::Result<api::VersionedValue> {
        let row = self.view.get(self.table(table)?, key).map_err(error)?;
        Ok(api::VersionedValue {
            value: row.value,
            commit_time: row.commit_time,
        })
    }

    fn scan(
        &self,
        table: &api::Table,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
    ) -> api::Result<Vec<api::VersionedRow>> {
        let table = self.table(table)?;
        self.view
            .scan(table, lower, upper, reverse, limit)
            .map_err(error)?
            .into_iter()
            .map(|row| {
                Ok(api::VersionedRow {
                    key: row.key,
                    value: row
                        .value
                        .ok_or_else(|| api::Error::invalid("snapshot scan returned a tombstone"))?,
                    commit_time: row.commit_time,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ops::Bound::*;

    fn commit(mut p: api::Participant<'_>) -> sto_core::clock::distributed::CommitTime {
        p.lock().unwrap();
        let time = p.timestamp().unwrap();
        p.validate().unwrap();
        p.install(time).unwrap();
        p.finish(true).unwrap();
        sto_core::clock::distributed::CommitTime::new(
            time,
            sto_core::clock::distributed::DistributedTerm::new(0).unwrap(),
        )
    }

    #[test]
    fn exported_base_survives_commit_abort_and_worker_reuse() {
        let path = tempfile::tempdir().unwrap().keep();
        eprintln!("exported base fixture: {}", path.display());
        let db = database(&path, 1, true).unwrap();
        let mut worker = db.worker().unwrap();
        let first = worker.create_table(api::TableConfig { id: 1 }).unwrap();
        let second = worker.create_table(api::TableConfig { id: 2 }).unwrap();
        let mut seed = worker.begin_participant(0).unwrap();
        for key in [b"a".as_slice(), b"a\0", b"b", b"z"] {
            seed.mutate(&first, 1, api::Mutation::Put, key, key, false)
                .unwrap();
        }
        let original_time = commit(seed);
        let mut tx = worker.begin_participant(0).unwrap();
        assert!(tx.export_read_view().is_err(), "capture is required");
        tx.capture_read_view().unwrap();
        assert!(tx.check_read_view().unwrap().is_current());
        let view = tx.export_read_view().unwrap();
        tx.mutate(&first, 1, api::Mutation::Put, b"a", b"own commit", false)
            .unwrap();
        tx.mutate(&first, 1, api::Mutation::Remove, b"b", b"", false)
            .unwrap();
        assert!(
            tx.export_read_view().is_err(),
            "private effects cannot be exported as the base"
        );
        commit(tx);

        let mut tx = worker.begin_participant(0).unwrap();
        tx.capture_read_view().unwrap();
        let after_commit = tx.export_read_view().unwrap();
        tx.mutate(&first, 1, api::Mutation::Put, b"a", b"aborted", false)
            .unwrap();
        tx.finish(false).unwrap();
        let mut tx = worker.begin_participant(0).unwrap();
        tx.mutate(&second, 2, api::Mutation::Put, b"unread", b"later", false)
            .unwrap();
        tx.mutate(&first, 1, api::Mutation::Put, b"a", b"worker reused", false)
            .unwrap();
        commit(tx);
        drop(worker);

        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let row = view.get(&first, b"a").unwrap();
                    assert_eq!(row.value.as_deref(), Some(b"a".as_slice()));
                    assert_eq!(row.commit_time, original_time);
                    assert_eq!(view.get(&first, b"b").unwrap().value, Some(b"b".to_vec()));
                    assert_eq!(view.get(&second, b"unread").unwrap().value, None);
                    let forward = view
                        .scan(&first, Excluded(b"a"), Included(b"b"), false, 8)
                        .unwrap();
                    assert_eq!(
                        forward.iter().map(|r| r.key.as_slice()).collect::<Vec<_>>(),
                        vec![b"a\0".as_slice(), b"b"]
                    );
                    let mut reverse = view
                        .scan(&first, Excluded(b"a"), Included(b"b"), true, 8)
                        .unwrap();
                    reverse.reverse();
                    assert_eq!(forward, reverse);
                    assert_eq!(
                        after_commit.get(&first, b"a").unwrap().value.as_deref(),
                        Some(b"own commit".as_slice())
                    );
                    assert_eq!(after_commit.get(&first, b"b").unwrap().value, None);
                });
            }
        });
        drop(after_commit);
        drop(view);
        drop(first);
        drop(second);
        drop(db);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn exported_base_rejects_foreign_tables_and_unseen_catalog_entries() {
        let path = tempfile::tempdir().unwrap().keep();
        eprintln!("exported base ownership fixture: {}", path.display());
        let db = database(path.join("first"), 1, true).unwrap();
        let other = database(path.join("second"), 1, true).unwrap();
        let mut worker = db.worker().unwrap();
        let mut foreign_worker = other.worker().unwrap();
        let table = worker.create_table(api::TableConfig { id: 1 }).unwrap();
        let foreign = foreign_worker
            .create_table(api::TableConfig { id: 1 })
            .unwrap();
        let mut tx = worker.begin_participant(0).unwrap();
        tx.capture_read_view().unwrap();
        let view = tx.export_read_view().unwrap();
        tx.finish(false).unwrap();
        let late = worker.create_table(api::TableConfig { id: 2 }).unwrap();
        for table in [&foreign, &late] {
            assert_eq!(
                view.get(table, b"key").unwrap_err().kind,
                api::ErrorKind::InvalidUse
            );
            assert_eq!(
                view.scan(table, Unbounded, Unbounded, false, 1)
                    .unwrap_err()
                    .kind,
                api::ErrorKind::InvalidUse
            );
        }
        assert_eq!(
            view.scan(
                &table,
                Unbounded,
                Unbounded,
                false,
                sto::MAX_READ_VIEW_ROWS + 1
            )
            .unwrap_err()
            .kind,
            api::ErrorKind::Capacity
        );
        assert_eq!(view.get(&table, b"key").unwrap().value, None);
        native_database(&db).unwrap().fence();
        assert_eq!(
            view.get(&table, b"key").unwrap_err().kind,
            api::ErrorKind::Fatal
        );
        drop(view);
        drop(table);
        drop(foreign);
        drop(late);
        drop(worker);
        drop(foreign_worker);
        drop(db);
        drop(other);
        std::fs::remove_dir_all(path).unwrap();
    }
}
