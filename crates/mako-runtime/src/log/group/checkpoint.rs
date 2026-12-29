//! One host snapshot covers every database, including members with no entries.
//! The host hashes, syncs and transports the whole directory recursively.
use super::{Cursor, Machine};
use crate::{
    application::Index,
    log::{ownership, rebuild},
    wire,
};
use raft_host::{Position, StateMachine};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const MANIFEST: &str = "MAKO-GROUP-CHECKPOINT";
const VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
struct Cut {
    version: u32,
    catalog: [u8; 32],
    position: Position,
    members: Vec<Member>,
}

#[derive(Serialize, Deserialize)]
struct Member {
    id: u64,
    position: Position,
    prefix: [u8; 32],
}

impl Member {
    fn verify_history(&self, index: &Index, shared: Position) -> Result<(), String> {
        if !index.history.belongs_to(self.id, shared.index) {
            return Err(format!(
                "database {} checkpoint history route mismatch",
                self.id
            ));
        }
        Ok(())
    }

    fn verify(&self, index: &Index, recovering: bool) -> Result<(), String> {
        if (!recovering && index.position != self.position.into())
            || prefix(index, self.position)? != self.prefix
        {
            return Err(format!("database {} checkpoint prefix mismatch", self.id));
        }
        Ok(())
    }
}

pub(super) fn image(path: &Path, id: u64) -> PathBuf {
    path.join(format!("db-{id:016x}"))
}

fn prefix(index: &Index, p: Position) -> Result<[u8; 32], String> {
    if p == Position::default() {
        return Ok([0; 32]);
    }
    rebuild::prefix(index, p).map_err(|e| e.to_string())
}

fn advance(from: Position, to: Position) -> Result<u64, String> {
    if (to.index == 0) != (to.term == 0)
        || to.term < from.term
        || (to.index == from.index && to.term != from.term)
        || to.index < from.index
    {
        return Err("invalid group checkpoint position".into());
    }
    Ok(to.index - from.index)
}

impl Cut {
    fn read(path: &Path) -> wire::Result<Self> {
        let manifest = path.join(MANIFEST);
        let meta = fs::symlink_metadata(&manifest).map_err(ownership::journal_error)?;
        if !meta.is_file() || meta.len() > wire::MAX_BYTES as u64 {
            return Err(ownership::corrupt("invalid group checkpoint manifest"));
        }
        let bytes = fs::read(manifest).map_err(ownership::journal_error)?;
        wire::decode(&bytes).map_err(ownership::corrupt)
    }

    fn check(
        &self,
        catalog: [u8; 32],
        expected: Position,
        applied: Position,
        local: &BTreeMap<u64, Position>,
    ) -> Result<(), String> {
        if self.version != VERSION
            || self.catalog != catalog
            || self.position != expected
            || self.members.iter().map(|m| m.id).ne(local.keys().copied())
        {
            return Err("group checkpoint catalog or cut mismatch".into());
        }
        // Each ordered entry advances one member, including host-only records.
        let mut remaining = advance(applied, expected)?;
        for member in &self.members {
            if member.position.term > expected.term {
                return Err("database term exceeds group checkpoint term".into());
            }
            remaining = remaining
                .checked_sub(advance(local[&member.id], member.position)?)
                .ok_or("database positions exceed group checkpoint")?;
        }
        if remaining != 0 {
            return Err("database positions do not cover group checkpoint".into());
        }
        Ok(())
    }
}

/// Validate the journal's original immutable images, before staging any of
/// them. A crash may have selected only a subset of this checkpoint.
pub(super) fn inspect_cut(
    path: &Path,
    p: Position,
    catalog: [u8; 32],
    data: &BTreeMap<u64, sto_rocksdb::recovery::Inspection>,
    local: &mut BTreeMap<u64, Position>,
    journal: &raft_host::JournalInspection,
) -> wire::Result<()> {
    let cut = Cut::read(path)?;
    cut.check(catalog, p, Position::default(), local)
        .map_err(ownership::corrupt)?;
    for member in &cut.members {
        let evidence = ownership::checkpoint(
            &image(path, member.id),
            0,
            true,
            member.position,
            &wire::encode(&(super::TAG, catalog, member.id))?,
            data.get(&member.id),
        )?;
        let index = Index::from_metadata(
            evidence
                .checkpoint_metadata()
                .map_err(ownership::data_error)?,
            crate::application::Position::from(member.position).into(),
            0,
            true,
            true, // Each catalog member is a separate single-owner database.
        )
        .map_err(ownership::corrupt)?;
        member.verify(&index, false).map_err(ownership::corrupt)?;
        member
            .verify_history(&index, p)
            .map_err(ownership::corrupt)?;
        if let Some(current) = data.get(&member.id) {
            ownership::verify_overlap(&current.evidence, &evidence, &index, member.id, journal)?;
        }
        local.insert(member.id, member.position);
    }
    Ok(())
}

impl Machine {
    fn captured_cut(&self, path: &Path, p: Position) -> Result<Cut, String> {
        let cut = Cut::read(path).map_err(|e| e.to_string())?;
        let local = self.states.keys().map(|&id| (id, Position::default())).collect();
        cut.check(self.catalog, p, Position::default(), &local)?;
        Ok(cut)
    }

    pub(super) fn for_cut(&self, path: &Path, p: Position,
        visit: impl Fn(&crate::log::State, &Path, Position, [u8; 32]) -> Result<(), String>) -> Result<(), String> {
        for member in self.captured_cut(path, p)?.members {
            visit(&self.states[&member.id], &image(path, member.id), member.position, member.prefix)?;
        }
        Ok(())
    }

    // The cursor may have advanced since capture. Check every private image
    // against the frozen catalog and its still-retained working boundary.
    pub(super) fn validate_capture(&self, path: &Path, p: Position) -> Result<(), String> {
        for member in self.captured_cut(path, p)?.members {
            let state = &self.states[&member.id];
            let index = state.checkpoint_index(&image(path, member.id), member.position)
                .map_err(|e| e.to_string())?;
            if index.base != member.position.index {
                return Err(format!("database {} has an unsealed checkpoint receipt", member.id));
            }
            member.verify(&index, false)?;
            member.verify_history(&index, p)?;
            member.verify(&state.index.lock(), true)?;
        }
        Ok(())
    }
    pub(super) fn capture(&self, path: &Path, p: Position) -> Result<(), String> {
        let cursor = self.cursor.lock();
        if p != cursor.position || cursor.local.keys().ne(self.states.keys()) {
            return Err("group checkpoint differs from applied prefix".into());
        }
        fs::create_dir(path).map_err(|e| e.to_string())?;
        let mut cut = Cut {
            version: VERSION,
            catalog: self.catalog,
            position: p,
            members: Vec::with_capacity(self.states.len()),
        };
        for (&id, state) in &self.states {
            let position = cursor.local[&id];
            state.create_checkpoint(&image(path, id), position)?;
            cut.members.push(Member {
                id,
                position,
                prefix: prefix(&state.index.lock(), position)?,
            });
        }
        let bytes = wire::encode(&cut).map_err(|e| e.to_string())?;
        fs::File::create_new(path.join(MANIFEST))
            .and_then(|mut file| file.write_all(&bytes))
            .map_err(|e| e.to_string())
    }

    fn inspect(&self, path: &Path, p: Position, cursor: &Cursor) -> wire::Result<Cut> {
        let cut = Cut::read(path)?;
        cut.check(self.catalog, p, cursor.position, &cursor.local)
            .map_err(ownership::corrupt)?;
        if cursor.local.keys().ne(self.states.keys()) {
            return Err(ownership::corrupt("incomplete database cursor"));
        }
        // Verify every member before selecting any generation. The native
        // adapter stages only a missing prefix. A covered member reads the
        // immutable image even when its selected data already has a suffix.
        for member in &cut.members {
            let state = &self.states[&member.id];
            let checkpoint = state.checkpoint_index(&image(path, member.id), member.position)?;
            member
                .verify_history(&checkpoint, p)
                .map_err(ownership::corrupt)?;
            member
                .verify(&checkpoint, cursor.recovering)
                .map_err(ownership::corrupt)?;
            let current = state.index.lock();
            let common = current.position.index.min(member.position.index);
            let first = checkpoint.base.max(current.base).max(1);
            if first <= common && !checkpoint
                .fingerprints
                .range(first..=common)
                .eq(current.fingerprints.range(first..=common))
            {
                return Err(ownership::corrupt(format!(
                    "database {} diverges from checkpoint",
                    member.id
                )));
            }
        }
        Ok(cut)
    }

    pub(super) fn validate(&self, path: &Path, p: Position) -> wire::Result<()> {
        self.inspect(path, p, &self.cursor.lock()).map(|_| ())
    }

    pub(super) fn install(&self, path: &Path, p: Position) -> wire::Result<()> {
        let mut cursor = self.cursor.lock();
        let cut = self.inspect(path, p, &cursor)?;
        for state in self.states.values() {
            let gate = state.gate.lock();
            state.ensure(&gate)?;
            if gate.active != 0 {
                return Err(wire::Error::new(
                    wire::ErrorCode::Busy,
                    "group checkpoint publication with active transactions",
                ));
            }
        }
        // Host authority is durable. On any failure the host fences all members
        // and repeats publication at startup before it replays the suffix.
        for member in &cut.members {
            let state = &self.states[&member.id];
            state.publish(&image(path, member.id), member.position)?;
            member
                .verify(&state.index.lock(), cursor.recovering)
                .map_err(ownership::corrupt)?;
        }
        cursor.local = cut
            .members
            .into_iter()
            .map(|m| (m.id, m.position))
            .collect();
        cursor.position = p;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        log::{LocalLog, State},
        migration::{Kind, Schema, TableSpec},
        storage::Store,
    };
    use std::{sync::Arc, time::Duration};

    fn position(index: u64) -> Position {
        Position {
            index,
            term: u64::from(index != 0),
        }
    }

    #[test]
    fn catalog_binds_exact_members_and_reachable_positions() {
        let local = BTreeMap::from([(7, position(2)), (9, position(0))]);
        let mut cut = Cut {
            version: VERSION,
            catalog: [5; 32],
            position: position(4),
            members: vec![
                Member {
                    id: 7,
                    position: position(4),
                    prefix: [1; 32],
                },
                Member {
                    id: 9,
                    position: position(0),
                    prefix: [0; 32],
                },
            ],
        };
        let check = |cut: &Cut| cut.check([5; 32], position(4), position(2), &local);
        check(&cut).unwrap();
        assert!(cut
            .check([4; 32], position(4), position(2), &local)
            .is_err());
        assert!(cut
            .check([5; 32], position(5), position(2), &local)
            .is_err());
        cut.members[0].position = position(3);
        assert!(check(&cut).is_err()); // One receipt missing from the suffix.
        cut.members[0].position = position(4);
        cut.members[1].position = position(1);
        assert!(check(&cut).is_err()); // Three commands in a two-entry suffix.
        cut.members[1].position = position(0);
        cut.members[1].id = 7;
        assert!(check(&cut).is_err());
        cut.members.pop();
        assert!(check(&cut).is_err());
    }

    #[test]
    fn only_recovery_can_reuse_an_advanced_generation_with_identical_prefix() {
        let mut index = Index::default();
        let idle = Member {
            id: 9,
            position: position(0),
            prefix: [0; 32],
        };
        idle.verify(&index, false).unwrap();
        index.position = position(1).into();
        index.fingerprints.insert(1, (1, [1; 32]));
        let cut = Member {
            id: 9,
            position: position(1),
            prefix: prefix(&index, position(1)).unwrap(),
        };
        index.position = position(2).into();
        index.fingerprints.insert(2, (1, [2; 32]));
        cut.verify(&index, true).unwrap();
        idle.verify(&index, true).unwrap();
        assert!(cut.verify(&index, false).is_err());
        index.fingerprints.insert(1, (1, [3; 32]));
        assert!(cut.verify(&index, true).is_err());
    }

    fn open(root: &Path) -> (Machine, Vec<Arc<Store>>) {
        let schema = Schema::new(
            vec![TableSpec {
                id: 1,
                name: "rows".into(),
                kind: Kind::Governed,
                warehouse: false,
                initial_owner: 0,
            }],
            1,
            0,
        )
        .unwrap();
        let mut stores = Vec::new();
        let mut states = BTreeMap::new();
        let fault = Arc::new(std::sync::atomic::AtomicBool::new(false));
        for id in [7u64, 9, 11] {
            let db = mako_storage_rocksdb::database(image(root, id), 0, true).unwrap();
            let persistent = db.persistent().unwrap();
            let log = LocalLog::new(Duration::from_secs(1)).unwrap();
            let store = Store::with_engine(0, false, log, db).unwrap();
            let state = State::prepare(
                &store,
                schema.clone(),
                id.to_be_bytes().to_vec(),
                persistent,
                Default::default(),
                true,
                fault.clone(),
            )
            .unwrap();
            stores.push(store);
            states.insert(id, state);
        }
        let machine = Machine {
            publication: parking_lot::Mutex::new(None),
            catalog: [5; 32],
            cursor: parking_lot::Mutex::new(Cursor {
                position: position(0),
                local: states.keys().map(|&id| (id, position(0))).collect(),
                recovering: true,
            }),
            states,
        };
        (machine, stores)
    }

    #[test]
    fn group_checkpoint_keeps_live_rows_and_completed_digests_separate() {
        use crate::application::tests::{commit_records, transaction};
        use crate::log::{
            group::envelope, JournalCommand, Operation, PendingCommand, Stamp, COMMAND_VERSION,
        };
        use sto_core::protocol::redo::Row;

        let root = tempfile::tempdir().unwrap();
        let snapshot = root.path().join("snapshot");
        let tx = transaction();
        let write = Row {
            table: 1,
            key: b"group".to_vec(),
            value: Some(b"intent".to_vec()),
            commit_time: tx.commit_time,
        };
        let [begin, prepare, decide, complete] = commit_records(&tx, write);
        let (source, _stores) = open(root.path());
        source.verify_recovered(position(0)).unwrap();
        let commands = [
            (7, begin.clone()),
            (9, begin),
            (7, prepare.clone()),
            (9, prepare.clone()),
            (7, decide),
            (7, complete),
        ];
        let cut = position(commands.len() as u64);
        for (i, (id, record)) in commands.into_iter().enumerate() {
            let sequence = i as u64 + 1;
            let vote = (record == prepare).then_some(tx.commit_time.timestamp());
            let body = wire::encode(&JournalCommand {
                version: COMMAND_VERSION,
                incarnation: 1,
                sequence,
                stamp: Stamp {
                    now_ms: sequence,
                    ..Default::default()
                },
                operation: Operation::Record(Box::new(record)),
            })
            .unwrap();
            // Simulate a proposal whose waiter timed out before apply.
            let state = &source.states[&id];
            state.gate.lock().pending.insert(
                (1, sequence),
                PendingCommand {
                    term: position(sequence).term,
                    bytes: body.clone(),
                    vote,
                },
            );
            source
                .apply(position(sequence), Some(&envelope(id, &body)))
                .unwrap();
            assert!(state.gate.lock().pending.is_empty());
        }
        source.capture(&snapshot, cut).unwrap();
        let (target, _target_stores) = open(&root.path().join("target"));
        // A lost waiter on the old leader can also be overtaken by a
        // snapshot, with no per-command apply to release the Prepare.
        let pending = PendingCommand {
            term: position(3).term,
            vote: Some(tx.commit_time.timestamp()),
            bytes: wire::encode(&JournalCommand {
                version: COMMAND_VERSION,
                incarnation: 1,
                sequence: 3,
                stamp: Stamp {
                    now_ms: 3,
                    ..Default::default()
                },
                operation: Operation::Record(Box::new(prepare.clone())),
            })
            .unwrap(),
        };
        let state = &target.states[&7];
        {
            let mut gate = state.gate.lock();
            gate.pending.insert((1, 3), pending.clone());
            gate.active = 1;
        }
        assert!(target.install(&snapshot, cut).is_err());
        {
            let mut gate = state.gate.lock();
            assert_eq!(gate.pending.get(&(1, 3)), Some(&pending));
            gate.active = 0;
        }
        target.install(&snapshot, cut).unwrap();
        assert!(state.gate.lock().pending.is_empty());
        target.verify_recovered(cut).unwrap();
        for id in [7, 9, 11] {
            let entry = target.states[&id].transaction(tx.id).unwrap();
            assert_eq!(entry, source.states[&id].transaction(tx.id).unwrap());
            if id == 11 {
                assert!(entry.is_none());
            } else {
                let saved = entry.unwrap();
                sto_core::protocol::journal::acknowledge(&prepare, &saved).unwrap();
                assert_eq!(saved.unresolved(), id == 9);
                let p = saved.participant.unwrap();
                assert_eq!(p.rows.is_some(), id == 9);
                assert_eq!(p.rows_digest.is_some(), id == 7);
            }
        }
        // The same transaction ID is finished at 7 and still prepared at 9.
        // Only the latter must prevent an advance to this exact HLC.
        let at = tx.commit_time.timestamp();
        let command = crate::history::Retained {
            cutoff: at,
            ..Default::default()
        }
        .command()
        .unwrap();
        target
            .apply(position(cut.index + 1), Some(&envelope(7, &command)))
            .unwrap();
        assert_eq!(target.states[&7].persistent.history_mark().0, at);
        assert_eq!(target.states[&9].index.lock().oldest_unfinished(), Some(at));
        assert!(target
            .apply(position(cut.index + 2), Some(&envelope(9, &command)))
            .is_err());
        assert!(target.states[&9].persistent.history_mark().0.is_zero());
        assert!(target.states[&11].persistent.history_mark().0.is_zero());
    }

    #[test]
    fn replay_rejects_wrong_routes_forks_and_uncommitted_images() {
        use crate::log::group::envelope;
        let root = tempfile::tempdir().unwrap();
        let (machine, _stores) = open(root.path());
        let p = position(1);
        machine.states[&7].apply(p, None).unwrap();
        // The host no-op at p belongs to 7. A second member at that
        // position still exceeds the committed group history.
        machine.states[&9].apply(p, None).unwrap();
        for bytes in [vec![0], envelope(8, b"unknown"), envelope(7, b"fork")] {
            assert!(machine.apply(p, Some(&bytes)).is_err());
            assert_eq!(machine.applied_position().unwrap(), position(0));
        }
        assert!(machine.apply(position(2), None).is_err());
        machine.apply(p, None).unwrap();
        assert!(machine.verify_recovered(p).is_err());
    }

    #[test]
    fn failed_member_fences_its_siblings() {
        let root = tempfile::tempdir().unwrap();
        let (machine, _stores) = open(root.path());
        let good = &machine.states[&9];
        good.ensure(&good.gate.lock()).unwrap();
        assert!(machine.states[&7].apply(position(1), Some(&[0])).is_err());
        assert!(good.ensure(&good.gate.lock()).is_err());
        assert!(good.apply(position(1), None).is_err());
        assert_eq!(good.applied_position().unwrap(), position(0));
    }

    #[test]
    fn preflight_all_images_and_retry_partial_native_publication() {
        let root = tempfile::tempdir().unwrap();
        let snapshot = root.path().join("snapshot");
        let target = root.path().join("target");
        let p = position(2);
        {
            let (source, _stores) = open(root.path());
            for id in [7, 9] {
                source.states[&id].apply(position(1), None).unwrap();
                source.cursor.lock().local.insert(id, position(1));
            }
            source.cursor.lock().position = p;
            source.verify_recovered(p).unwrap();
            source.capture(&snapshot, p).unwrap();
        }
        {
            let (machine, _stores) = open(&target);
            let missing = root.path().join("missing");
            fs::rename(image(&snapshot, 9), &missing).unwrap();
            assert!(machine.install(&snapshot, p).is_err());
            assert_eq!(machine.states[&7].position().unwrap(), position(0));
            fs::rename(&missing, image(&snapshot, 9)).unwrap();
            machine.validate(&snapshot, p).unwrap();
            // A crash after selecting the first generation leaves mixed CURRENTs.
            machine.states[&7]
                .publish_checkpoint(&image(&snapshot, 7), position(1))
                .unwrap();
        }
        {
            let (machine, _stores) = open(&target);
            assert_eq!(machine.states[&7].position().unwrap(), position(1));
            assert_eq!(machine.states[&9].position().unwrap(), position(0));
            machine.install(&snapshot, p).unwrap();
            assert_eq!(machine.states[&9].position().unwrap(), position(1));
            assert_eq!(machine.states[&11].position().unwrap(), position(0));
            machine.verify_recovered(p).unwrap();
            machine.states[&7].apply(position(2), None).unwrap();
        }
        let (machine, _stores) = open(&target);
        machine.install(&snapshot, p).unwrap();
        assert_eq!(machine.states[&7].position().unwrap(), position(2));
        assert_eq!(machine.cursor.lock().local[&7], position(1));
        assert_eq!(machine.cursor.lock().position, p);
        // The durable suffix must still be replayed before opening admission.
        assert!(machine.verify_recovered(p).is_err());
    }
}
