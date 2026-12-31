use super::*;
pub(super) struct Application(pub Arc<sto::Database>);
fn position(p: api::LogPosition) -> sto::Position {
    sto::Position {
        index: p.index,
        term: p.term,
    }
}
fn external(p: sto::Position) -> api::LogPosition {
    api::LogPosition {
        index: p.index,
        term: p.term,
    }
}
impl api::PersistentApplication for Application {
    fn bind_local_journal(
        &self,
        barrier: Arc<dyn Fn() -> std::io::Result<()> + Send + Sync>,
    ) -> api::Result<bool> {
        self.0.bind_local_journal(barrier).map_err(error)
    }
    fn flush_local(&self, retire: bool) -> api::Result<()> {
        self.0.flush_local(retire).map_err(error)
    }
    fn property_int_value(&self, name: &str) -> api::Result<Option<u64>> {
        self.0.property_int_value(name).map_err(error)
    }
    fn history_mark(&self) -> api::HistoryMark {
        self.0.history_mark()
    }
    fn history_evidence(&self) -> api::Result<api::HistoryEvidence> {
        self.0.history_evidence().map_err(error)
    }
    fn history_idle(&self) -> bool {
        self.0.history_idle()
    }
    fn history_clock(&self) -> api::Result<MakoTimestamp> {
        self.0.distributed_clock().map_err(error)
    }
    fn apply_history(
        &self,
        p: api::LogPosition,
        fingerprint: [u8; 32],
        cutoff: MakoTimestamp,
        metadata: &api::Metadata,
    ) -> api::Result<()> {
        self.0
            .record_history(
                &sto::distributed::Prefix {
                    position: position(p),
                    fingerprint,
                },
                cutoff,
                metadata,
            )
            .map_err(error)
    }
    fn refresh_history(&self) -> api::Result<()> {
        self.0.refresh_history().map_err(error)
    }
    fn flush_history(&self) -> api::Result<()> {
        self.0.flush_history().map_err(error)
    }
    fn snapshot_get(
        &self,
        table: u16,
        key: &[u8],
        at: MakoTimestamp,
    ) -> api::Result<api::VersionedValue> {
        let row = self.0.snapshot_get(table.into(), key, at).map_err(error)?;
        Ok(api::VersionedValue {
            value: row.value,
            commit_time: row.commit_time,
        })
    }
    fn snapshot_scan(
        &self,
        table: u16,
        lower: Bound<&[u8]>,
        upper: Bound<&[u8]>,
        reverse: bool,
        limit: usize,
        at: MakoTimestamp,
    ) -> api::Result<Vec<api::VersionedRow>> {
        Ok(self
            .0
            .snapshot_scan(table.into(), lower, upper, reverse, limit, at)
            .map_err(error)?
            .into_iter()
            .map(|row| api::VersionedRow {
                key: row.key,
                value: row.value.expect("live history scan"),
                commit_time: row.commit_time,
            })
            .collect())
    }

    fn database_id(&self) -> api::Result<[u8; 32]> {
        self.0.database_id().map_err(error)
    }
    fn initial_state_id(&self) -> api::Result<[u8; 32]> {
        self.0.initial_state_id().map_err(error)
    }
    fn data_path(&self) -> &Path {
        self.0.data_path()
    }
    fn bind_creation(&self, settings: &[u8]) -> api::Result<()> {
        self.0.bind_creation(settings).map_err(error)
    }
    fn bootstrap_pending(&self) -> api::Result<bool> {
        self.0.bootstrap_pending().map_err(error)
    }
    fn complete_bootstrap(&self, journal: [u8; 32]) -> api::Result<()> {
        self.0.finish_creation(Some(journal)).map_err(error)
    }
    fn durable(&self) -> bool {
        self.0.distributed_durable()
    }
    fn bind_identity(&self, identity: &[u8]) -> api::Result<()> {
        self.0.bind_distributed_identity(identity).map_err(error)
    }
    fn position(&self) -> api::Result<api::LogPosition> {
        self.0.applied().map(external).map_err(error)
    }
    fn table_ids(&self) -> api::Result<Vec<u64>> {
        self.0
            .list_tables()
            .map(|tables| tables.into_iter().map(|t| t.id).collect())
            .map_err(error)
    }
    fn ensure_tables(&self, ids: &[u16]) -> api::Result<()> {
        for id in ids {
            self.0.distributed_table(u64::from(*id)).map_err(error)?;
        }
        Ok(())
    }
    fn page(
        &self,
        table: u16,
        after: Option<&[u8]>,
        limit: usize,
    ) -> api::Result<api::CheckpointPage> {
        let (rows, end) = self
            .0
            .distributed_page(table.into(), after, limit)
            .map_err(error)?;
        Ok(api::CheckpointPage {
            rows: rows
                .into_iter()
                .map(|r| api::CheckpointRow {
                    key: r.key,
                    value: r.value,
                    commit_time: r.commit_time,
                })
                .collect(),
            end,
        })
    }
    fn has_rows(&self) -> api::Result<bool> {
        self.0.has_rows().map_err(error)
    }
    fn pending_import(&self) -> api::Result<Option<[u8; 32]>> {
        self.0.pending_import().map_err(error)
    }
    fn begin_import(&self, digest: [u8; 32]) -> api::Result<()> {
        self.0.begin_import(digest).map_err(error)
    }
    fn finish_import(&self, digest: [u8; 32]) -> api::Result<()> {
        self.0.finish_import(digest).map_err(error)
    }
    fn bootstrap(&self, rows: &[api::RedoRow]) -> api::Result<()> {
        self.0
            .bootstrap_distributed(&rows.iter().map(native_row).collect::<Vec<_>>())
            .map_err(error)
    }
    fn apply_batches(&self, batches: &[api::ApplicationBatch]) -> api::Result<()> {
        let prefixes = batches
            .iter()
            .map(|b| sto::distributed::Prefix {
                position: position(b.position),
                fingerprint: b.fingerprint,
            })
            .collect::<Vec<_>>();
        let rows = batches
            .iter()
            .map(|b| b.rows.iter().map(native_row).collect::<Vec<_>>())
            .collect::<Vec<_>>();
        let effects = batches
            .iter()
            .enumerate()
            .map(|(i, b)| sto::distributed::Batch {
                prefix: &prefixes[i],
                rows: &rows[i],
                metadata: &b.metadata,
            })
            .collect::<Vec<_>>();
        self.0.apply_distributed_batch(&effects).map_err(error)
    }
    fn metadata(&self) -> api::Result<api::Metadata> {
        self.0.distributed_metadata().map_err(error)
    }
    fn visit_metadata(&self, visit: &mut dyn FnMut(&[u8], &[u8]) -> bool) -> api::Result<()> {
        self.0.visit_distributed_metadata(visit).map_err(error)
    }
    fn metadata_value(&self, key: &[u8]) -> api::Result<Option<Vec<u8>>> {
        self.0.distributed_metadata_value(key).map_err(error)
    }
    fn apply(
        &self,
        p: api::LogPosition,
        fingerprint: [u8; 32],
        rows: &[api::RedoRow],
        metadata: &api::Metadata,
    ) -> api::Result<()> {
        let rows = rows
            .iter()
            .map(|row| sto::distributed::Row {
                table: u64::from(row.table),
                key: row.key.clone(),
                value: row.value.clone(),
                commit_time: row.commit_time,
            })
            .collect::<Vec<_>>();
        self.0
            .apply_distributed(
                Some(&sto::distributed::Prefix {
                    position: position(p),
                    fingerprint,
                }),
                &rows,
                metadata,
            )
            .map_err(error)
    }
    fn create_checkpoint(&self, path: &Path, p: api::LogPosition) -> api::Result<()> {
        self.0.freeze_checkpoint(path, position(p)).map_err(error)
    }
    fn seal_checkpoint(&self, path: &Path, p: api::LogPosition, fingerprint: [u8; 32]) -> api::Result<()> {
        self.0.seal_checkpoint(path, position(p), fingerprint).map_err(error)
    }
    fn compact_receipts(&self, p: api::LogPosition) -> api::Result<()> {
        self.0.compact_receipts(position(p)).map_err(error)
    }
    fn checkpoint_metadata(
        &self,
        path: &Path,
        p: api::LogPosition,
        identity: &[u8],
    ) -> api::Result<(api::LogPosition, api::Metadata, api::HistoryEvidence)> {
        self.0
            .distributed_checkpoint_state(path, position(p), identity)
            .map(|(p, m, mark)| (external(p), m, mark))
            .map_err(error)
    }
    fn publish_checkpoint(&self, path: &Path, p: api::LogPosition) -> api::Result<()> {
        self.0.publish_checkpoint(path, position(p)).map_err(error)
    }
}

fn native_row(row: &api::RedoRow) -> sto::distributed::Row {
    sto::distributed::Row {
        table: row.table.into(),
        key: row.key.clone(),
        value: row.value.clone(),
        commit_time: row.commit_time,
    }
}
