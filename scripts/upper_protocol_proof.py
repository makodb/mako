#!/usr/bin/env python3
"""Source correspondence audit and semantic controls for the production core.

The native adapters remain trusted. This checks their entry points, not their
semantics. See docs/developer/upper-layer-contracts.md for that boundary.
"""
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
import ast
import re
import shutil
import tempfile
import tomllib
import shard_host_core_proof as host

ROOT = host.ROOT
CORE = ROOT / 'crates/sto-core/src/protocol/verified'
LEGACY = ROOT / 'crates/sto-core/verification'
RETENTION = ROOT / 'src/deptran/raft/core/src/retention.rs'
ENTRY = 'crates/sto-core/src/protocol/verified/mod.rs'
LEGACY_ENTRY = 'crates/sto-core/verification/legacy.rs'
RETENTION_ENTRY = str(RETENTION.relative_to(ROOT))
HISTORY_ROOT = ROOT / 'crates/sto-rocksdb'
HISTORY_ENTRY = 'crates/sto-rocksdb/verification/history.rs'
BOOTSTRAP_ROOT = ROOT / 'crates/raft-host'
BOOTSTRAP_ENTRY = 'crates/raft-host/verification/bootstrap.rs'
BOOTSTRAP_FILES = ('src/bootstrap_core.rs', 'verification/bootstrap.rs', 'verification/bootstrap_proofs.rs')
ADAPTERS = {
    'crates/mako-runtime/src/replication.rs': [
        'host.change_membership_before(', 'host.status().term, *expected_index, desired, deadline,',
        'Err(raft_host::AdmissionError::Unknown)', 'proposal.wait_until(deadline)',
        'self.membership_confirmation_index >= self.index', 'self.membership_confirmed > self.voters.len() / 2',
        'self.membership_confirmed <= self.voters.len()', 'host.read_barrier(', 'registry.receipts.get(', 'membership.snapshot()'],
    'crates/mako-runtime/src/membership.rs': ['core::accept_version(', 'core::can_coordinate(', 'core::can_participate(', 'store.epochs.cut()', 'store.epochs.drained(', 'e.unresolved()', 'crate::client::resolve_transaction('],
    'crates/mako-runtime/src/manager/registry.rs': ['core::allocate(', 'core::activate(', 'core::drain(', 'core::seal(', 'core::cancel(', 'core::retire(', 'self.log.save_registry(', 'actor.retirement_status(', 'core::can_reconfigure(', 'core::replica_complete('],
    'src/cluster/manager.rs': ['CoordinatorState::from_metadata(', 'self.metadata_gate()?', 'Operation::Receive', 'Request::Finish', 'wire::PUBLISH', 'self.host.can_migrate('],
    'crates/mako-runtime/src/manager/log.rs': ['impl StateMachine for Machine', 'batch.revision == state.revision',
        'state.registry_write != proposal.position', '.filter(|r| r.pending())',
        'host.read_barrier(', 'ProposalStatus::Applied', 'file.sync_all()'],
    'crates/mako-runtime/src/gateway_protocol.rs': ['core::Request', 'core::COMMITTED',
        'Message::NumberedGateway {', 'acknowledged: prepared.sequence - 1,'],
    'crates/mako-runtime/src/migration_ranges.rs': ['impl contract::RangeLocks for Provider', 'impl contract::RangeGuard for Guard', 'self.inner.enter()', 'active.io.point(', 'active.io.range('],
    'crates/mako-runtime/src/migration_storage.rs': ['crate::migration_ranges::scan(', 'crate::migration_ranges::point(', 'commit::coordinate(&mut effects)', '.prepared_rows_for(transaction.id, transaction.commit_time)'],
    'src/cluster/runtime.rs': ['self.host.acquire_range(plan)', 'self.host.reset_ranges()', 'guard.drained()', 'guard.finish()'],
    'crates/mako-rocksdb/src/lib.rs': ['self.db.check_admission(session)?', 'self.db.check_admission(&**session).err()', 'check(session.authority())'],
    'crates/mako-rocksdb/src/snapshot.rs': ['self.check_admission(&*session)', 'session.rollback()'],
    'crates/mako-rocksdb/src/runtime.rs': ['tx.authority()', 'authority: Option<u64>', 'client.begin(', 'tx.get_routed(', 'tx.mutate_routed(', 'tx.scan_routed(', 'tx.commit()', 'client::resolve_transaction(',
        'file_exists(&sidecar.join("ADOPTING"))?', '!managed || pending'],
    'crates/sto-masstree-api/src/native.rs': [
        'self.worker.phase(ParticipantPhase::Collecting)',
        'p.lock_writes()', 'p.validate()', 'p.install(time)',
        'self.worker.phase(ParticipantPhase::Validated)', 'self.worker.protocol.uncertain = true'],
    'crates/sto-masstree/src/lib.rs': ['impl TObject for Adapter', 'cx.try_lock(', 'self.check_native(',
        '.install(', 'fn intents(', 'txn.visit_items('],
    'src/mako/storage/mtree_rows.cc': ['mako_row_read(', 'mako_row_check(', 'mako_row_lock(',
        'mako_write_prepare(', 'mako_row_install(', 'mako_row_unlock('],
    'crates/sto-masstree/src/rows.rs': ['mako_rows_abi()', 'mako_rows_lookup_read(', 'mako_rows_lookup_copy(', 'mako_row_read(',
        'mako_row_lock(', 'mako_write_prepare(', 'mako_row_install(', 'mako_row_unlock('],
    'crates/sto-core/src/protocol/admission.rs': [
        'core::admit(', 'core::claim(', 'core::completed(',
        'sessions::claim_attempt(', 'sessions::on_lease(',
        'self.last.as_ref() == Some(request) && self.response.is_some()'],
    'crates/sto-core/src/protocol/remote.rs': [
        'Message::OpenNumberedStream {', 'Message::OpenStream {'],
    'crates/sto-core/src/protocol/participant.rs': ['crate::protocol::verified::admission::release_protection(', 'self.engine.execute(', 'self.engine.retain_uncertain()'],
    'crates/sto-core/src/protocol/journal.rs': [
        'state.sessions.check_receipt(session, request)?',
        'state.sessions.record(', 'state.sessions.check_lookup(',
        'policy::transition(', 'policy::valid(state)', 'checked_change(owner, durable, prior, record)',
        'self.receipt != *receipt', 'self.rows.as_deref() == Some(rows)',
        'saved == rows_digest(rows)', 'policy::matches_prepare(entry.policy_state(), p.compare(rows, receipt))',
        'participant.rows.take()', 'participant.rows_digest = Some(rows_digest(rows))',
        'if change.publish {', 'debug_assert_eq!(entry.policy_state(), change.next)', 'super::redo::is_sorted(rows)'],
    'crates/sto-core/src/protocol/sessions.rs': [
        'session.id != request.client', 'self.active(session, request.sequence)?.kind != Kind::Gateway',
        'policy::allocate(', 'policy::admit(', 'policy::advance(', 'policy::allow_record(',
        'policy::terminal(', 'policy::expire(', 'policy::discard(', 'policy::discard_reply(',
        'policy::execute_body(', 'policy::compatible(', 'self.replies.remove(',
        'policy::same_token(live.token, session.token)', 'policy::valid_token(*token)',
        'policy::valid_token(live.token)', 'policy::within_budget(', 'policy::rerun(',
        'admission == Admission::Retry, live.ack, id.attempt,',
        'policy::allow_reply(', 'policy::close(', 'book.check_request(key, u64::MAX)?', 'policy::crosses_participant(',
        'leases.crosses_participant(id.incarnation, live.ack)', 'leases.crosses_participant(session, u64::MAX)',
        'policy::sealable(logged, number, Limits::MAX_WINDOW)', 'policy::sealable(live.ack, n, Limits::MAX_WINDOW)'],
    'crates/sto-core/src/protocol/journal/memory.rs': [
        'self.sessions.command(', 'self.sessions.publish(', 'running.reserve(', 'running.retain_participant(',
        'pin.pending_prefix(&state.sessions)?'],
    'crates/mako-runtime/src/application/session.rs': [
        'self.sessions.command(', 'self.sessions.publish(', 'self.transactions.remove(',
        'self.receipts.remove(', 'delete(metadata_key(2,', 'delete(metadata_key(3,',
        'delete(metadata_key(5,'],
    'crates/mako-runtime/src/client/session.rs': [
        'sessions.open(Kind::Client)', 'sessions.reserve(', 'state.delivered.remove(',
        'sessions.close(state.session)'],
    'crates/mako-runtime/src/gateway/numbered.rs': [
        'sessions.reserve(', 'self.finish_run(', 'core::Gateway::numbered(', 'sessions.respond(',
        '.gateway_receipt(request, Some(id.session()))?'],
    'crates/mako-runtime/src/storage.rs': [
        'return self.log.gateway_receipt_for(session, request)',
        'self.log.sessions().is_some() && sto_core::protocol::sessions::numbered(request.client)'],
    'crates/mako-runtime/src/log_session.rs': [
        'Kind::Gateway => Some(self.authority()?.1)', 'binding.leads(&binding.state.gate.lock(), term)?',
        'running.reserve(', 'running.begin_expiry(', 'running.command_stamp(', 'self.propose(', 'sessions::issued_id(',
        'running.retain_participant(', 'pin.pending_prefix(&index.sessions)?',
        'pin.pending_prefix(&binding.state.index.lock().sessions)?'],
    'crates/sto-core/src/protocol/epoch.rs': ['Epochs::new(1)', 'state.enter()', '.cut()', '.drained(cut)', 'state.release(self.epoch)'],
    'crates/sto-core/src/protocol/range_lock.rs': ['policy::ordinary_access(', 'policy::current(', 'policy::enter_io(', 'policy::exit_io(', 'policy::finishable(', 'policy::reset('],
    'crates/mako-runtime/src/receiver.rs': ['Lane::new(', 'prepared::transaction(&mut lane, request)', 'entry.unresolved()', 'lane.engine_mut().restore(id)', 'lane.claimed_id(', 'sessions.check_packet(', 'lane.claim_attempt('],
    'crates/mako-runtime/src/prepared.rs': ['impl ParticipantEngine for NativeEngine', 'admission::historical_prepare(', 'admission::historical_operation(', 'core::begin_prepare(', 'core::prepared(', 'core::finish(', 'store.journal.lookup(id)?', 'Record::Prepare', 'Record::Complete', '.prepared_rows_for(transaction.id, transaction.commit_time)',
        'sessions.retain_participant(id)?', 'self.pin_participant(&store, id)?', 'self.participant_pin.take()'],
    'crates/mako-storage-masstree/src/lib.rs': ['impl api::ParticipantBackend for Participant', 'self.native.validate()', 'redo::sort(&mut rows)', 'self.certificate.claim.unnamed', '.votes.register(id, commit_time, rows)', 'self.certificate.claim.vote = None', 'self.native.install(', 'self.1.check(id, rows)'],
    'crates/sto-core/src/protocol/commit.rs': ['driver::coordinate(&mut adapter, count)', 'impl<E: Effects> driver::Effects for Adapter', 'self.effects.lock(', 'self.effects.register()', 'self.effects.prepare(', 'self.effects.decide(', 'self.effects.complete(', 'self.effects.abort_unprepared('],
    'crates/mako-runtime/src/rpc.rs': ['impl sto_core::protocol::contracts::Transport for Network'],
    'crates/mako-runtime/src/client.rs': ['remote::Remotes', 'admission::historical_attempt(', 'admission::historical_route(', 'impl Effects for NativeEffects', 'commit::coordinate(&mut effects)', 'TransactionAction::Lock', 'TransactionAction::Prepare', 'Record::Begin', 'Record::Decide'],
    'crates/mako-runtime/src/gateway.rs': ['client.run(', 'transaction.gateway_receipt('],
    'crates/mako-runtime/src/log.rs': ['impl<C: Into<Mode>> Journal for Log<C>', 'Mode::Local', 'Mode::Raft', 'journal::preflight(', 'index.check_unowned(rows)?', '.check_prepare(record.transaction().id, rows)', 'index.journal(', 'binding.host.propose(', 'ProposalStatus::Applied', 'journal::acknowledge(', 'recovery::materialized_replay(', 'recovery::materialized_checkpoint(', 'self.flush_locked(',
        'ownership::bind(', 'config.create = binding.creating()', 'self.flush().map_err(ownership::application_error)?',
        'self.persistent.complete_bootstrap()', 'fn recovery_origin(', 'self.checkpoint_index(path, p)?',
        'index.sessions.check_receipt(session, request)?', 'let (binding, term) = self.authority()?; let answer = binding.state.gateway_receipt(session, request)?; binding.leads(&binding.state.gate.lock(), term)?',
        'raft_host::retention::collapse(', 'index.fingerprints.split_off(&p.index)'],
    'crates/mako-runtime/src/log_ownership.rs': ['JournalInspection::check_allocation(', 'JournalInspection::check_local_allocation(',
        'decide(Disk {', 'journal.plan_open(', 'require_new_journal(', 'head.verify(', 'journal.verify_applied('],
    'crates/mako-runtime/src/node.rs': ['let open = inspect(', 'config.storage_identity()?', 'log.start_backing('],
    'crates/mako-mongodb/src/storage.rs': ['sto_rocksdb::control_path(&documents)', 'backend::raft::inspect(&documents, &config)?', 'Database::replicated(&documents, config, inspected)?'],
    'crates/mako-mongodb/src/storage/backend/raft.rs': ['sto_rocksdb::recovery::check_unpublished(', 'data.check_bootstrap(None)?', 'JournalInspection::check_allocation(config, &id)',
        'decide(Disk {', 'journal.plan_open(', 'journal.verify_applied(', 'self.db.complete_bootstrap()', 'config.create = binding.creating()'],
    'crates/mako-runtime/src/log/group.rs': ['ownership::inspect_pair(', 'if log.group() != group', 'JournalBinding::fresh_group(', 'ownership::require_new_journal(', 'state.flush()', 'publication.seal(&ids)', 'state.persistent.complete_bootstrap()', 'publication.finish()'],
    'crates/mako-runtime/src/log/group/checkpoint.rs': ['let cut = self.inspect(path, p, &cursor)?', 'state.publish(&image(path, member.id), member.position)?'],
    'crates/mako-runtime/src/node/group.rs': ['sto_rocksdb::recovery::check_unpublished(', 'NewGroup::allocate()', 'NewGroup::from_intent(&root)', 'Sha256::digest(encode(&(group_id, voters))?)', '.check_bootstrap(Some(&member.config.native_tables()?))',
        'write_pending(&root, &marker, false)', 'group::journal_identity(', 'group::check_unbound(', 'group::inspect(', 'fs::rename(self.root.join(PENDING), self.root.join("GROUP"))'],
    'crates/mako-storage-api/src/lib.rs': ['fn bootstrap_pending(&self) -> Result<bool>', 'fn complete_bootstrap('],
    'crates/mako-storage-rocksdb/src/persistent.rs': ['.bootstrap_distributed(', '.apply_distributed_batch(', 'fn complete_bootstrap(', 'fn bootstrap_pending('],
    'crates/mako-rocksdb-store/src/lib.rs': ['write.set_sync(durability == Durability::Sync)', 'write.disable_wal(durability == Durability::None)', 'path.join("CURRENT").try_exists()?', 'options.set_wait(true)'],
    'crates/mako-rocksdb-store/src/cloud.rs': ['Lease::acquire(', 'mark_dirty(&dirty)?', 'cloud.flush()?', 'Self::reopen_s3(root, &name, base)?', 'sync(&cloud.path)?', 'sync(root)?'],
    'crates/sto-rocksdb/src/recovery.rs': ['directory::check_adoption(',
        'fn bootstrap_pending(', 'fn database_id(', 'directory::pending(', 'fn new_id('],
    'src/deptran/raft/store/src/journal/inspection.rs': ['lock(&path, false)?', 'if database.is_some() && path.try_exists()?', 'base.get(crate::base::KEY_SNAP)?', 'Recovered::read(&base, &id)?'],
    'src/deptran/raft/store/src/journal.rs': ['Journal::create_bound(', 'journal.flush()', 'fs::rename(&side, path)', 'if create && journal.sequence != 0',
        'None => vec![0]', 'base::load_checked(base, identity, u16::MAX)?', 'if !base.scan(b"")?.is_empty()',
        'Op::Put(KEY_DATABASE.to_vec(), database.to_vec())', 'base::ops_for(&initial, 0, &mut 0, &mut ops)', 'base.persist(&ops)?',
        'validate_record(&self.state, &record)?', 'self.base.persist(&ops)'],
    'src/deptran/raft/store/src/base.rs': ['Op::Put(KEY_HARD.to_vec(), v)', 'Op::Put(entry_key(from + k as u64), v)',
        'Op::Put(KEY_C.to_vec(), seq.to_le_bytes().to_vec())', 'base.scan(b"e")?', 'if index != expect'],
    'src/deptran/raft/store/src/rocks.rs': ['wopts.disable_wal(sync_writes && !journal)', 'wopts.set_sync(sync_writes && journal)',
        'self.db.write_opt(batch, &self.wopts)', 'options.set_wait(self.sync_writes || self.journal)', 'iterator.status().map_err(read_error)?',
        'fn checkpoint_barrier(', 'self.db.flush_wal(true)'],
    'src/deptran/raft/store/src/journal/placement.rs': ['fn publish(', 'f.write_all(FORMAT)?', 'publish_file(path, BINDING, &marker)?', 'file.sync_all()?', 'fs::rename(tmp, root.join(name))?'],
    'crates/raft-host/src/lib.rs': ['fn complete_bootstrap(', 'fn recovery_origin('],
    'crates/raft-host/src/inspection.rs': ['durable::NewGroup::pending(config, Some(database), Some(&verified.header))?',
        'bootstrap_core::decide(Disk {', 'direct != header.direct_founder()', 'entries: state.entries.len()', 'e.1.as_slice() == [0]', 'if config.create && reader.sequence() != 0', 'machine.recovery_origin('],
    'crates/raft-host/src/runtime.rs': ['Opened::start(cfg, &placement, binding)?',
        'machine.complete_bootstrap()?', 'opened.readdress(cfg)?',
        'crate::retention::publish_cut(', 'crate::retention::may_trim(',
        'raft_core::retention::discarded(', 'crate::retention::covered_reply(',
        'crate::retention::admit('],
    'crates/mako-runtime/src/log/materialization.rs': ['recovery::materialization_batch(', 'application.apply_batches(', 'gate.materialization.clear()'],
    'crates/mako-runtime/src/application.rs': ['result.validate(owner, durable)?', 'entry.validate(owner, durable)?', 'journal::transition(', 'self.own(id)', 'result.own(id)', 'self.sessions.record(', 'result.sessions.restore(', 'self.session_metadata(', 'self.publish_session(', 'raft_host::retention::valid_span('],
    'crates/sto-rocksdb/src/checkpoint.rs': ['rocks.checkpoint(', 'sync_tree(', 'crate::directory::publish(', 'file.sync_all()', 'fs::rename('],
    'crates/sto-rocksdb/src/history.rs': ['snapshot.read(table, key, at)', 'snapshot.visit(table, start, end, reverse, at,', 'if let Some(value) = version.value'],
    'crates/sto-rocksdb/src/row.rs': ['crate::history_core::at_or_before(', 'suffix != &bytes[..16]', '0 if payload.is_empty() => None', 'bytes.extend_from_slice(&self.generation.to_be_bytes())'],
    'crates/sto-rocksdb/src/layout.rs': ['.read_at(', '.scan_at::<Error>(', 'Version::from_entry(bytes, at, suffix)', 'self.native.write_versioned(&puts, META, ops)'],
    'crates/mako-rocksdb-store/src/versioned.rs': ['rows.set_comparator_with_ts(', 'batch.put_cf_with_ts(', 'options.set_timestamp(time)', 'bt.cmp(at)',
        'options.set_wal_recovery_mode(DBRecoveryMode::TolerateCorruptedTailRecords)',
        'layout, false, DBRecoveryMode::TolerateCorruptedTailRecords,', 'layout, create, DBRecoveryMode::AbsoluteConsistency,'],
    'crates/sto-rocksdb/src/distributed.rs': ['history_core::install(', 'Install::Repeat => continue', 'Install::Stale => return Err(Error::StaleCommitTime)', 'shadow.insert(', 'history_core::next_generation(old_version)', 'rocks.write_rows(&writes, &ops)',
        'std::fs::remove_file(self.root.join("ADOPTING"))?', 'std::fs::File::open(&self.root)?.sync_all()?',
        'key.strip_prefix(&[0xff])', 'batch.push((physical, value))'],
    'crates/sto-rocksdb/src/database.rs': ['history_core::at_or_before(', 'history_core::next_generation(old)', 'rocks.write_rows(&writes, &ops)',
        'crate::directory::open(', 'if sync_writes { Durability::Sync } else { Durability::Wal }',
        'bytes.extend_from_slice(mako_rocksdb_store::versioned::COMPARATOR_NAME.as_bytes())'],
    'crates/sto-rocksdb/src/transaction.rs': ['retained.lock_writes()', 'self.core.certify()', 'self.seal(time, MAX_COMMAND_BYTES)', 'crate::history_core::can_vote(', 'meta.held.load(', 'item.local.time.timestamp()', 'self.vote = Some(time)', 'self.db.apply_reserved(&rows)'],
    'crates/mako-storage-rocksdb/src/lane.rs': ['self.bind(commit_time)?', 'prepared.admit_distributed(time)', 'id.is_some() && u64::from(table) != m.table', 'redo::sort(&mut logical)', 'shared.votes.register(id, commit_time, logical)', 'self.vote.take()', 'prepared.install_distributed(commit_time)'],
    'crates/mako-storage-api/src/votes.rs': ['.entry(id)', 'expected.as_deref() != Some(rows)', 'remove(&self.id)'],
    'crates/mako-storage-rocksdb/src/lib.rs': ['self.0.votes.check(id, rows)'],
    'crates/sto-rocksdb/src/directory.rs': ['check_adoption(root, group, true, tables.is_some(), tables)?', 'check_private_generation(&root.join("generation-0"),', 'check_private_generation(&generation,', 'crate::recovery::database_id(&db)?', 'format != format_bytes(group, durable)', 'check_adoption(&root, group, durable, distributed, tables)?',
        'if pending(root)? { Ok(RocksBlobs::inspect_rows(path, META, layout)?) } else { Ok(RocksBlobs::inspect_working_rows(path, META, layout)?) }',
        'Placement::Local if resuming => { Store::open_existing_strict(', 'Placement::Local => Store::from_native(Arc::new(RocksBlobs::reopen_working_rows(',
        'file.sync_all()', 'fs::rename(', 'publish_link(',
        'write(&pending, &identity)?', 'native.ensure_metadata(META, block_layout)?', 'key: crate::recovery::DATABASE_ID', 'write(&root.join("CURRENT"), name.as_bytes())?'],
    'crates/raft-host/src/durable.rs': ['NewGroup::reserve(cfg, database.as_deref())', 'Self::pending(cfg, database, None)?', 'Self::allocate()?', 'fs::rename(&temp, &path)?', 'fs::remove_file(&path)?', 'sync_parent(&path)?',
        'self.log.journal.persist(raw)?', 'Membership::bootstrap(cfg.peers.clone())?', 'NewGroup::allocate()', 'random.read_exact(&mut bytes)?', 'membership.readdress('],
    'crates/raft-host/src/local.rs': ['Opened::start(&cfg, placement, binding)?',
        'disk.journal.persist(', 'ProposalStatus::Applied', 'raft_core::retention::may_trim(',
        'Some(Step::CreateJournal | Step::AppendFirst)', 'entries: vec![(1, encode_command(None))]', 'machine.complete_bootstrap()?', 'opened.readdress(&cfg)?',
        'saved.ordered()', '.apply_ordered(position, entry)',
        'raft_core::retention::publish_cut(', '.checkpoint_barrier()'],
    'crates/raft-host/src/wire.rs': [
        'entry.fingerprint(at, previous)', 'cache.at == position && cache.previous == previous'],
    'crates/raft-host/src/history.rs': [
        'crate::retention::checkpoint_due(', 'crate::retention::admit(', 'crate::retention::drain_count(',
        'self.suffix.drain(..count as usize)'],
    'crates/mako-runtime/src/gateway_client.rs': ['crate::gateway_protocol::GatewayClient'],
}


# The native adapters provide the evidence for may_trim. Check the order
# inside each adapter in addition to the regular call-site inventory.
CHECKPOINT_STEPS = [
    ('src/deptran/raft/store/src/base.rs', (
        'ops.push(Op::Put(KEY_SNAP.to_vec(), snapshot_bytes(s)))',
        'ops.push(Op::DeleteRange(entry_key(0), entry_key(s.index + 1)))')),
    ('src/deptran/raft/store/src/journal.rs', (
        'base::ops_for(&record, sequence, &mut top, &mut ops)',
        'checkpoint_order(&ops, cut)', 'self.base.persist(&ops)', 'self.state.apply(record)?')),
    ('src/deptran/raft/store/src/journal.rs', (
        'self.barrier(true)?', 'self.read_selection(order)', 'self.base.get(base::KEY_SNAP)',
        'Ok(SelectedCheckpoint {')),
    ('crates/raft-host/src/local.rs', (
        'disk.journal.persist(Record { snapshot: Some(SnapRef',
        'let selected = disk.journal.checkpoint_barrier().inspect_err(fence)?',
        'if !raft_core::retention::may_trim(cut.index, manifest.position.index, validated, '
        'selected.names(manifest.position.term, &name), selected.index(), '
        'selected.select_op(), selected.trim_op(),)',
        'opened.checked.history.compact(cut.index, seal, true)?',
        'self.machine.checkpoint_committed(&image.directory, cut)?',
        'collect_artifacts(&self.config.directory, Some(&name)')),
    ('crates/raft-host/src/durable.rs', (
        'self.log.journal.persist(raw)?',
        'crate::runtime::confirm_checkpoint(&mut self.log.journal, at, &manifest, &name)?',
        'self.history.compact(at.index, manifest.seal, keep)?', 'self.state.apply(record)?')),
    ('crates/raft-host/src/runtime.rs', (
        'let selected = journal.checkpoint_barrier()?',
        'if !crate::retention::may_trim(requested.index, manifest.position.index, '
        'requested == manifest.position, selected.names(manifest.position.term, name), '
        'selected.index(), selected.select_op(), selected.trim_op(),)')),
    ('crates/raft-host/src/runtime.rs', (
        'Event::CreateSnapshot {', '.into_created()',
        'self.application.send(Application::Compact(image.clone(), reply.clone()))',
        'self.retired_images.push(old); } self.applied_bytes')),
]
for adapter, steps in CHECKPOINT_STEPS:
    ADAPTERS.setdefault(adapter, []).extend(steps)


def audit_checkpoint_order():
    for name, steps in CHECKPOINT_STEPS:
        code = re.sub(r'\s+', '', host.core_code((ROOT/name).read_text()))
        sites = [re.sub(r'\s+', '', step) for step in steps]

        def ordered(source):
            return (all(source.count(site) == 1 for site in sites)
                    and all(source.index(a) < source.index(b) for a, b in zip(sites, sites[1:])))

        if not ordered(code):
            raise SystemExit(f'Checkpoint selection/cleanup order changed: {name}')
        # Negative control for each edge, including the actual atomic batch
        # and both host paths. The same call sites remain present.
        for a, b in zip(sites, sites[1:]):
            start, end = code.index(a), code.index(b)
            reversed_pair = code[:start] + b + code[start + len(a):end] + a + code[end + len(b):]
            if ordered(reversed_pair):
                raise SystemExit(f'Checkpoint order audit accepted swapped steps: {name}: {a}, {b}')


def audit_file(path, source):
    code = host.core_code(source)
    host.audit_core_tokens(path.with_name('lib.rs') if path.name == 'mod.rs' else path, code)
    checked = code.replace('#![forbid(unsafe_code)]', '')
    if re.search(r'verifier::|\bassume\s*\(|(?<!fn )\badmit\s*\(|\bassume_specification\b|\bexternal|\brlimit\b|\bunsafe', checked):
        raise SystemExit(f'{path}: verifier escape')
    if path.name == 'mod.rs':
        if re.sub(r'pub mod \w+;', '', checked).strip():
            raise SystemExit(f'{path}: executable code outside verus!')
        return
    start = checked.find('verus! {')
    if start < 0 or re.sub(r'use [^;]+;', '', checked[:start]).strip():
        raise SystemExit(f'{path}: executable code before verus!')
    depth = 0
    for index in range(checked.index('{', start), len(checked)):
        depth += {'{':1, '}':-1}.get(checked[index], 0)
        if depth == 0:
            if checked[index+1:].strip():
                raise SystemExit(f'{path}: executable code after verus!')
            break
    else:
        raise SystemExit(f'{path}: unmatched verus! block')

def audit_configuration():
    crate = ROOT/'crates/sto-core'
    manifest = tomllib.loads((crate/'Cargo.toml').read_text())
    if manifest.get('lib') != {'path':'src/lib.rs'} or (crate/'build.rs').exists() or 'build' in manifest['package'] or 'target' in manifest:
        raise SystemExit('STO canonical source/build configuration changed')
    for name in ('vstd','verus_builtin','verus_builtin_macros'):
        if manifest['dependencies'][name] != {'version':'='+host.CRATES_VERSION, 'optional':True}:
            raise SystemExit(f'{name}: STO Verus pin/configuration drift')
        if 'dep:'+name not in manifest['features']['protocol']:
            raise SystemExit('STO protocol must use pinned Verus dependencies')
    root = host.core_code((crate/'src/lib.rs').read_text())
    parent = host.core_code((crate/'src/protocol/mod.rs').read_text())
    if not re.search(r'#\[cfg\(feature = ""\)\]\s*pub mod protocol;', root):
        raise SystemExit('STO production protocol module mapping changed')
    if '#[cfg(feature = "protocol")]\npub mod protocol;' not in (crate/'src/lib.rs').read_text():
        raise SystemExit('STO protocol feature mapping changed')
    declaration = re.search(r'((?:#\[[^\]]*\]\s*)*)pub mod protocol;', root)
    if not declaration or re.sub(r'\s+', '', declaration[1]) != '#[cfg(feature="")]':
        raise SystemExit('STO protocol declaration has alternate attributes')
    if root.count('mod protocol') != 1 or parent.count('pub mod verified;') != 1:
        raise SystemExit('STO verified module mapping changed')
    # Module declarations cannot replace the canonical files via cfg/path/include.
    expected = {'admission','commit','contracts','epoch','journal','participant','range_lock','redo','remote','sessions','wire','verified'}
    stripped = parent.replace('#![forbid(unsafe_code)]','')
    stripped = stripped.replace('#[allow(clippy::too_many_arguments)]\npub mod verified;', 'pub mod verified;')
    if set(re.findall(r'pub mod (\w+);',stripped)) != expected or re.sub(r'pub mod \w+;', '', stripped).strip():
        raise SystemExit('STO protocol module declarations changed')
    if 'mod coordinator' in parent or 'legacy_coordinator' in root:
        raise SystemExit('Historical coordinator reentered production')


def audit():
    audit_configuration()
    if tomllib.loads((BOOTSTRAP_ROOT/'Cargo.toml').read_text())['dependencies']['vstd'] != '='+host.CRATES_VERSION:
        raise SystemExit('Bootstrap policy Verus pin drift')
    if (ROOT/BOOTSTRAP_ENTRY).read_text() != '#[path = "../src/bootstrap_core.rs"]\npub mod bootstrap_core;\npub mod bootstrap_proofs;\n':
        raise SystemExit('Bootstrap policy mapping changed')
    production = host.core_code((BOOTSTRAP_ROOT/'src/lib.rs').read_text())
    if not re.search(r'(?:^|;)\s*pub mod bootstrap_core;', production) or production.count('mod bootstrap_core') != 1:
        raise SystemExit('Production bootstrap policy mapping changed')
    for name in ('src/bootstrap_core.rs', 'verification/bootstrap_proofs.rs'):
        path = BOOTSTRAP_ROOT/name
        audit_file(path, path.read_text())
    audit_checkpoint_order()
    if tomllib.loads((HISTORY_ROOT/'Cargo.toml').read_text())['dependencies']['vstd'] != '='+host.CRATES_VERSION:
        raise SystemExit('Historical version policy pin drift')
    if (ROOT/HISTORY_ENTRY).read_text() != '#[path = "../src/history_core.rs"]\npub mod history_core;\npub mod history_proofs;\n':
        raise SystemExit('Historical version policy mapping changed')
    if 'mod history_core;' not in (HISTORY_ROOT/'src/lib.rs').read_text():
        raise SystemExit('Production omits historical version policy')
    for name in ('src/history_core.rs', 'verification/history_proofs.rs'):
        path = HISTORY_ROOT/name
        audit_file(path, path.read_text())
    files = sorted(CORE.glob('*.rs'))
    declared = set(re.findall(r'pub mod (\w+);', (CORE/'mod.rs').read_text()))
    if declared != {p.stem for p in files if p.name != 'mod.rs'}:
        raise SystemExit('Core module graph mismatch')
    for path in files:
        audit_file(path, path.read_text())
    audit_file(LEGACY/'legacy_coordinator.rs', (LEGACY/'legacy_coordinator.rs').read_text())
    audit_file(RETENTION, RETENTION.read_text())
    legacy_root = host.core_code((LEGACY/'legacy.rs').read_text()).strip()
    if legacy_root != '#[path = ""]\npub mod coordinator;' or '#[path = "legacy_coordinator.rs"]' not in (LEGACY/'legacy.rs').read_text():
        raise SystemExit('Historical proof target mapping changed')
    raft_root = host.core_code((RETENTION.parent/'lib.rs').read_text())
    if not re.search(r'(?:^|;)\s*pub mod retention;', raft_root) or raft_root.count('mod retention') != 1:
        raise SystemExit('Raft production retention mapping changed')
    # Audit controls use the same parser as the unchanged crate.
    path = CORE/'admission.rs'
    for bad in ('#[cfg(verus_keep_ghost)]\n', '#[verifier::external_body]\n'):
        try:
            audit_file(path, path.read_text().replace('pub fn active(', bad+'pub fn active(', 1))
        except SystemExit:
            pass
        else:
            raise SystemExit('Core source audit accepted a proof bypass')
    # A second entry for an existing adapter would silently drop its old checks.
    inventory = next(n.value for n in ast.parse(Path(__file__).read_text()).body
                     if isinstance(n, ast.Assign) and any(isinstance(t, ast.Name) and t.id == 'ADAPTERS'
                                                         for t in n.targets))
    if not isinstance(inventory, ast.Dict) or len(inventory.keys) != len(ADAPTERS):
        raise SystemExit('Duplicate or invalid trusted adapter inventory')
    for name, sites in ADAPTERS.items():
        source = (ROOT/name).read_text()
        for site in sites:
            if re.sub(r'\s+', '', site) not in re.sub(r'\s+', '', source):
                raise SystemExit(f'Trusted adapter mapping changed: {name}: {site}')
    for crate in ('shard-host-core',):
        deps = tomllib.loads((ROOT/'crates'/crate/'Cargo.toml').read_text())['dependencies']
        if deps['vstd'] != '='+host.CRATES_VERSION:
            raise SystemExit(f'{crate}: Verus pin drift')
    print('Protocol source audit: canonical verified modules, historical coordinator and Raft retention; explicit trusted adapter mappings; bypass controls rejected', flush=True)

# name, source, unique executable mutation, replacement, module, function.
CONTROLS = [
    ('replica admits a newly captured unrecovered term', 'replica.rs',
     '(Some(term), None) => term != 0 && self.prepared == term,',
     '(Some(term), None) => term != 0,', 'replica', 'Gate::allows'),
    ('replica recovery view admits another term', 'replica.rs',
     'term != 0 && term == target && self.recovering == Some(target),',
     'term != 0 && self.recovering == Some(target),', 'replica', 'Gate::allows'),
    ('replica ignores shutdown at admission', 'replica.rs',
     'if self.stopped { return false; }', 'if false { return false; }', 'replica', 'Gate::allows'),
    ('replica publishes a failed recovery', 'replica.rs',
     'let ready = !self.stopped && self.recovering == Some(term) && term != 0 && recovered;',
     'let ready = !self.stopped && self.recovering == Some(term) && term != 0;', 'replica', 'Gate::finish'),
    ('replica recovery accepts a different final authority', 'replica.rs',
     'matches!(effects.authority(), Some(current) if current == term)',
     'matches!(effects.authority(), Some(current) if current != 0)', 'replica', 'recover'),
    ('replica recovery skips sequencer repair', 'replica.rs',
     '|| !effects.sequencers() { return false; }\n    matches!(effects.authority(), Some(current) if current == term)',
     '{ return false; }\n    true', 'replica', 'recover'),
    ('progress removes successful delivery fairness', 'progress.rs',
     'forall|task: A, from: nat| tasks.contains(task) ==>\n            #[trigger] eventually_done(done, task, from),',
     'true,', 'progress', 'finite_obligations_eventually_complete'),
    ('progress only counts Commit completion', 'progress.rs',
     's.journals[p].outcome != super::two_phase::Decision::Pending)', 's.journals[p].outcome == super::two_phase::Decision::Commit)',
     'progress', 'saved_decision_eventually_finishes_every_member'),
    ('progress admits new pins into the captured epoch', 'range_history.rs',
     'Pin { epoch: s.current,', 'Pin { epoch: s.cut,',
     'range_progress', 'no_new_pin_enters_an_old_cut'),
    ('progress omits one retained pin from release fairness', 'range_progress.rs',
     'forall|id: u64, from: nat| old_pins(states(0), cut).contains(id) ==>',
     'forall|id: u64, from: nat| old_pins(states(0), cut).contains(id) && id != 0 ==>',
     'range_progress', 'captured_epoch_eventually_drains'),
    ('historical handle survives a routing generation change', 'admission.rs',
     '{ match (saved, current) { (Some(a), Some(b)) => a == b, (None, None) => true, _ => false } }', '{ true }', 'admission', 'historical_route'),
    ('historical attempt may already contain writes', 'admission.rs',
     '{ !wrote && valid_time && same_handle }', '{ valid_time && same_handle }', 'admission', 'historical_attempt'),
    ('historical participant accepts mutations', 'admission.rs',
     '{ (!historical || (!wrote && executing)) && (!snapshot_only || !mutating) }',
     '{ !historical || (!wrote && executing) }', 'admission', 'historical_operation'),
    ('historical participant votes Prepare', 'admission.rs',
     '{ !snapshot_only }', '{ true }', 'admission', 'historical_prepare'),
    ('OCC validates before the global barrier', 'occ.rs',
     '(o.read_at)(key) < h[t].barrier < (o.validated_at)(key)',
     '(o.read_at)(key) < h[t].barrier && (o.read_at)(key) < (o.validated_at)(key)',
     'occ', 'earlier_barrier_installed_before_read'),
    ('OCC ignores a conflicting retained lock', 'occ.rs',
     '&&& !held(h[w].writes[key], (o.validated_at)(key))', '&&& true',
     'occ', 'earlier_barrier_installed_before_read'),
    ('OCC ignores intervening installed versions', 'occ.rs',
     '&&& !(h[w].writes[key].installed is Some\n            && (o.read_at)(key) <= h[w].writes[key].installed->Some_0 <= (o.validated_at)(key))',
     '&&& true', 'occ', 'earlier_barrier_installed_before_read'),
    ('OCC permits overlapping conflicting write locks', 'occ.rs',
     'disjoint(#[trigger] h[a].writes[key], #[trigger] h[b].writes[key])',
     'h[a].writes.contains_key(key) && h[b].writes.contains_key(key)',
     'occ', 'conflicting_writes_follow_barriers'),
    ('OCC reads an older installed version', 'occ.rs',
     '&&& h[w].writes[key].installed->Some_0 <=\n            h[(o.observed)(key)->Some_0].writes[key].installed->Some_0',
     '&&& true', 'occ', 'observed_version_is_serial'),
    ('OCC only validates the present keys of a predicate', 'occ.rs',
     '&& #[trigger] h[t].reads[r].region.contains(key) ==>\n        read_contract(h, t, h[t].reads[r], key)',
     '&& #[trigger] h[t].reads[r].region.contains(key) && (h[t].reads[r].observed)(key) is Some ==>\n        read_contract(h, t, h[t].reads[r], key)',
     'occ', 'earlier_barrier_installed_before_read'),
    ('driver skips a write-lock effect', 'driver.rs', 'if !effects.lock(member) {', 'if false {', 'driver', 'coordinate'),
    ('driver skips prepare effects', 'driver.rs', 'let prepared = effects.prepare(member);', 'let prepared = true;', 'driver', 'coordinate'),
    ('driver proposes Commit after a No vote', 'driver.rs', 'let proposed = if all_yes { Decision::Commit } else { Decision::Abort };', 'let proposed = Decision::Commit;', 'driver', 'coordinate'),
    ('driver aborts after an unknown decision', 'driver.rs', 'if matches!(saved, Decision::Pending) { return RunResult::DecisionUnknown; }', 'if matches!(saved, Decision::Pending) { cleanup(effects, count); return RunResult::DecisionUnknown; }', 'driver', 'coordinate'),
    ('driver abandons later completion after one failure', 'driver.rs', 'acknowledged = acknowledged && ok;', 'if !ok { return RunResult::Completed { decision: saved, acknowledged: false }; }', 'driver', 'coordinate'),
    ('driver withholds successful acknowledgement', 'driver.rs', 'let mut acknowledged = true;', 'let mut acknowledged = false;', 'driver', 'coordinate'),
    ('range admits overlap after its epoch cut', 'ranges.rs', '{ !overlaps || epoch <= cut }', '{ true }', 'ranges', 'ordinary_access'),
    ('range enters migration I/O before drain', 'ranges.rs', 'if *io || !drained { return false; }', 'if *io { return false; }', 'ranges', 'enter_io'),
    ('range resets while migration I/O is live', 'ranges.rs', 'incarnation == u64::MAX || live_io { None }', 'incarnation == u64::MAX { None }', 'ranges', 'reset'),
    ('range history permits migration before pins drain', 'range_history.rs', '&& !s.io && drained(s) {', '&& !s.io {', 'range_history', 'preserves_invariant'),
    ('range history releases prepared pins', 'range_history.rs', '&& (s.pins[id].phase == Phase::Committed || s.pins[id].phase == Phase::Aborted) {', '&& true {', 'range_history', 'prepared_pin_cannot_be_released'),
    ('range guard drop releases reservation', 'range_history.rs', 'Event::DropGuard => Some(s),', 'Event::DropGuard => Some(State { active: false, ..s }),', 'range_history', 'dropping_guard_retains_reservation'),
    ('epoch cut forgets retained pins', 'epochs.rs', 'self.current += 1;', 'self.current += 1; self.active.clear();', 'epochs', 'Epochs::cut'),
    ('epoch release discards another pin in the same epoch', 'epochs.rs', 'if count == 1 { self.active.remove(&epoch); }', 'if count > 0 { self.active.remove(&epoch); }', 'epochs', 'Epochs::release'),
    ('epoch drain overlooks the cut itself', 'epochs.rs', 'if *first <= cut {', 'if *first < cut {', 'epochs', 'Epochs::drained'),
    ('durable 2PC commits without every prepare', 'commit_history.rs', '&&& (command == j::Command::Decide(super::two_phase::Decision::Commit) ==> all_prepared(s))', '&&& true', 'commit_history', 'preserves_invariant'),
    ('durable 2PC completes without authoritative decision', 'commit_history.rs', 'j::Command::Complete(d) => s.journals[0].decision == d,', 'j::Command::Complete(d) => true,', 'commit_history', 'preserves_invariant'),
    ('durable 2PC acknowledges before participant completion', 'commit_history.rs', 'Event::Acknowledge => all_finished(s)', 'Event::Acknowledge => true', 'commit_history', 'preserves_invariant'),
    ('journal changes digest function on replay', 'commit_history.rs',
     'after.digest == s.digest && match event', 'true && match event', 'commit_history', 'same_image_step'),
    ('journal forgets a live intent at checkpoint', 'commit_history.rs',
     'if s.journals[member].has_rows { Stored::Rows(payload) }',
     'if s.journals[member].has_rows { Stored::Absent }', 'commit_history', 'stored_evidence_suffices'),
    ('journal repeats committed effects', 'journal.rs', 'publish = matches!(d, Decision::Commit) && matches!(s.outcome, Decision::Pending);', 'publish = matches!(d, Decision::Commit);', 'journal', 'transition'),
    ('journal accepts changed prepared intent', 'journal.rs', 'if !matches_prepare(s, comparison)', 'if matches!(s.outcome, Decision::Abort)', 'journal', 'transition'),
    ('journal accepts a digest in place of live rows', 'journal.rs',
     's.has_rows && matches!(comparison, PayloadMatch::Exact)', 's.has_rows && matches!(comparison, PayloadMatch::Exact | PayloadMatch::Digest)', 'journal', 'matches_prepare'),
    ('journal ignores changed completed intent', 'journal.rs',
     's.has_digest && matches!(comparison, PayloadMatch::Digest)', 's.has_digest', 'journal', 'matches_prepare'),
    ('journal forgets completed digest', 'journal.rs',
     'after.has_digest = s.intent;', 'after.has_digest = false;', 'journal', 'transition'),
    ('journal retains completed rows', 'journal.rs',
     'after.has_rows = false;', 'after.has_rows = s.has_rows;', 'journal', 'transition'),
    ('journal rehydrates completed rows on retry', 'journal.rs',
     'after.has_rows = matches!(s.outcome, Decision::Pending);', 'after.has_rows = true;', 'journal', 'transition'),
    ('journal overwrites a saved decision', 'journal.rs', '|| !agrees(s.decision, d) || !agrees(s.outcome, d) { return None; }', '|| !agrees(s.outcome, d) { return None; }', 'journal', 'transition'),
    ('journal rejects all valid operations', 'journal.rs', 'if !valid(s) { return None; }', 'if true { return None; }', 'journal', 'transition'),
    ('session reissues a previous ID', 'sessions.rs', 'high < proposed && active < limit as usize', 'high <= proposed && active < limit as usize', 'sessions', 'allocate'),
    ('session repeats a lease for another attempt', 'sessions.rs',
     'Some((_, lease)) if previous != number', 'Some((_, lease)) if false', 'sessions', 'claim_attempt'),
    ('session lets a packet borrow another attempt lease', 'sessions.rs',
     '    bound == 0 || bound == attempt\n}', '    true\n}', 'sessions', 'on_lease'),
    ('session admits a late body under a pending acknowledgement', 'sessions.rs',
     'n != other && n > prefix && other > ack', 'n != other && other > ack', 'sessions', 'compatible'),
    ('session acknowledges a retained participant', 'sessions.rs',
     'Some(number) => number <= prefix,', 'Some(number) => number < prefix,', 'sessions', 'crosses_participant'),
    ('session issues a number beyond the seal window', 'sessions.rs',
     'logged < n && n - logged <= maximum as u64', 'logged < n', 'sessions', 'sealable'),
    ('session executes another body after registration', 'sessions.rs',
     'pinned && !(registered || control)', 'pinned && !control', 'sessions', 'execute_body'),
    ('session restarts an acknowledged number', 'sessions.rs', 'else if n <= ack { Admission::Old }\n    else if retained { Admission::Retry }\n    else if n - ack > window as u64', 'else if n < ack { Admission::Old }\n    else if retained { Admission::Retry }\n    else if n - ack > window as u64', 'sessions', 'admit'),
    ('session starts again instead of replaying', 'sessions.rs', 'else if retained { Admission::Retry }\n    else if n - ack > window as u64', 'else if retained { Admission::Start }\n    else if n - ack > window as u64', 'sessions', 'admit'),
    ('session deletes before acknowledgement or expiry', 'sessions.rs',
     'terminal(s) && discard_reply(n, ack, expired)', 'terminal(s)', 'sessions', 'discard'),
    ('session deletes a live prepare', 'sessions.rs',
     'terminal(s) && discard_reply(n, ack, expired)', 'discard_reply(n, ack, expired)', 'sessions', 'discard'),
    ('session drops an unacknowledged control reply', 'sessions.rs',
     'expired || ack >= n', 'true', 'sessions', 'discard_reply'),
    ('session starts a transaction over a control reply', 'sessions.rs',
     '!control && (matches!(choice, Admission::Retry)', '(matches!(choice, Admission::Retry)', 'sessions', 'allow_record'),
    ('session publishes on a duplicate Begin', 'sessions.rs',
     '=> j::emits(prior(s), c),', '=> j::emits(prior(s), c) || c == j::Command::Begin,', 'sessions', 'retention_step'),
    ('session accepts another client with the same ID', 'sessions.rs',
     'saved[0] == sent[0] && saved[1] == sent[1] && !(sent[0] == 0 && sent[1] == 0)\n', 'saved[0] == sent[0] && !(sent[0] == 0 && sent[1] == 0)\n', 'sessions', 'same_token'),
    ('session accepts a request without a token', 'sessions.rs',
     'saved[0] == sent[0] && saved[1] == sent[1] && !(sent[0] == 0 && sent[1] == 0)\n', 'saved[0] == sent[0] && saved[1] == sent[1]\n', 'sessions', 'same_token'),
    ('session opens with a zero token', 'sessions.rs',
     '    same_token(token, token)\n', '    true\n', 'sessions', 'valid_token'),
    ('session byte limit refuses a retry', 'sessions.rs',
     '    retained || stored < limit ||', '    stored < limit ||', 'sessions', 'within_budget'),
    ('session byte limit is ignored', 'sessions.rs',
     '    retained || stored < limit || (ack < n && n - ack == 1)\n', '    true\n', 'sessions', 'within_budget'),
    ('session full of later replies blocks the first gap', 'sessions.rs',
     ' || (ack < n && n - ack == 1)\n', '\n', 'sessions', 'within_budget'),
    ('session admits a second gap over budget', 'sessions.rs',
     'ack < n && n - ack == 1', 'ack < n && n - ack <= 2', 'sessions', 'within_budget'),
    ('session runs a committed gateway request again', 'sessions.rs',
     'gateway && terminal(s) && matches!(s.decision, Decision::Abort)', 'gateway && terminal(s)', 'sessions', 'rerun'),
    ('session runs a request again before its abort completed', 'sessions.rs',
     'gateway && terminal(s) && matches!(s.decision, Decision::Abort)', 'gateway && matches!(s.decision, Decision::Abort)', 'sessions', 'rerun'),
    ('session runs an aborted embedded transaction again', 'sessions.rs',
     'gateway && terminal(s) && matches!(s.decision, Decision::Abort)', 'terminal(s) && matches!(s.decision, Decision::Abort)', 'sessions', 'rerun'),
    ('session reruns an unfinished or committed number', 'sessions.rs',
     's.saved is Some && abandoned(s.gateway, prior(s))\n            && t == Slot { saved: Some(j::next(vacant()', 's.saved is Some\n            && t == Slot { saved: Some(j::next(vacant()', 'sessions', 'retention_step'),
    ('session overwrites a final answer', 'sessions.rs',
     '!control && (abandoned || matches!(choice, Admission::Start))', 'abandoned || matches!(choice, Admission::Start)', 'sessions', 'allow_reply'),
    ('session replaces a registered transaction with a reply', 'sessions.rs',
     '!control && (abandoned || matches!(choice, Admission::Start))', '!control && (abandoned || matches!(choice, Admission::Start | Admission::Retry))', 'sessions', 'allow_reply'),
    ('session closes over an undecided transaction', 'sessions.rs',
     '    !(running || unresolved)\n', '    !running\n', 'sessions', 'close'),
    ('session closes under a running transaction', 'sessions.rs',
     '    !(running || unresolved)\n', '    !unresolved\n', 'sessions', 'close'),
    ('session enables a write after removal', 'sessions.rs',
     'writable(choice, command == j::Command::Begin, s.control)',
     '(writable(choice, command == j::Command::Begin, s.control) || !s.live)', 'sessions', 'retention_step'),
    ('session regresses a prefix', 'sessions.rs', 'if sent <= ack { Some(ack) }', 'if sent <= ack { Some(sent) }', 'sessions', 'advance'),
    ('session skips an unfinished number', 'sessions.rs', 'else if crosses_unfinished { None }', 'else if crosses_unfinished { Some(sent) }', 'sessions', 'advance'),
    ('session expires a running or undecided transaction', 'sessions.rs', 'current && !running && !unresolved && last <= now && now - last >= idle\n}\n\npub open spec fn finished', 'current && last <= now && now - last >= idle\n}\n\npub open spec fn finished', 'sessions', 'expire'),
    ('journal completes before coordinator decision', 'journal.rs', 'matches!(d, Decision::Pending) || (coordinator && !same_decision(s.decision, d))', 'matches!(d, Decision::Pending)', 'journal', 'transition'),
    ('materialization skips a log position', 'recovery.rs', '    materialized < u64::MAX && first == materialized + 1\n        && first <= last && last <= applied\n}', '    materialized < u64::MAX\n        && first <= last && last <= applied\n}', 'recovery', 'materialization_batch'),
    ('materialization publishes unapplied effects', 'recovery.rs', '    materialized < u64::MAX && first == materialized + 1\n        && first <= last && last <= applied\n}', '    materialized < u64::MAX && first == materialized + 1\n        && first <= last\n}', 'recovery', 'materialization_batch'),
    ('checkpoint accepts a lagging RocksDB image', 'recovery.rs', '    validated && materialized == applied\n}', '    validated && materialized <= applied\n}', 'recovery', 'materialized_checkpoint'),
    ('recovery accepts materialization beyond commitment', 'recovery.rs', '    if materialized <= committed { Some(materialized) } else { None }\n}', '    Some(materialized)\n}', 'recovery', 'materialized_replay'),
    ('checkpoint ignores row cut', 'recovery.rs', '    paused && row_cut == applied && metadata_cut == applied\n        && saved_prepares == required_prepares\n}', '    paused && metadata_cut == applied\n        && saved_prepares == required_prepares\n}', 'recovery', 'checkpoint_ready'),
    ('checkpoint forgets prepared obligations', 'recovery.rs', '    paused && row_cut == applied && metadata_cut == applied\n        && saved_prepares == required_prepares\n}', '    paused && row_cut == applied && metadata_cut == applied\n}', 'recovery', 'checkpoint_ready'),
    ('checkpoint runs across publication', 'recovery.rs', '    paused && row_cut == applied && metadata_cut == applied\n        && saved_prepares == required_prepares\n}', '    row_cut == applied && metadata_cut == applied\n        && saved_prepares == required_prepares\n}', 'recovery', 'checkpoint_ready'),
    ('checkpoint cuts beyond application', 'retention.rs',
     'same_prefix && base < cut && cut <= applied && applied <= committed',
     'same_prefix && base < cut && applied <= committed', 'retention', 'publish_cut'),
    ('checkpoint switches to a different history', 'retention.rs',
     'same_prefix && base < cut && cut <= applied && applied <= committed',
     'base < cut && cut <= applied && applied <= committed', 'retention', 'publish_cut'),
    ('checkpoint drains a later command', 'retention.rs',
     'else { Some(cut - base) }', 'else if cut - base < len { Some(len) } else { Some(cut - base) }',
     'retention', 'drain_count'),
    ('receipt deletion before journal publication', 'retention.rs',
     'base <= cut && cut <= head && cut <= authorized', 'base <= cut && cut <= head', 'retention', 'collapse'),
    ('receipt deletion without boundary', 'retention.rs',
     'boundary_present && cut != 0', 'cut != 0', 'retention', 'collapse'),
    ('receipt span accepts a gap', 'retention.rs',
     'count == head - base + 1 }', 'count <= head - base + 1 }', 'retention', 'valid_span'),
    ('unknown proposal treated as discarded', 'retention.rs',
     'last < index || (saved_term != 0 && saved_term != term))\n}',
     'last < index || saved_term != term)\n}', 'retention', 'discarded'),
    ('checkpoint does not start at threshold', 'retention.rs',
     'threshold != 0 && applied_bytes >= threshold', 'threshold != 0 && applied_bytes > threshold', 'retention', 'checkpoint_due'),
    ('writes bypass hard byte limit', 'retention.rs',
     '    retained < hard_limit\n}', '    true\n}', 'retention', 'admit'),
    ('covered RPC accepts an unrelated cut', 'retention.rs',
     '    same_prefix && sent_end <= cut\n}', '    sent_end <= cut\n}', 'retention', 'covered_reply'),
    ('restart loses last retry', 'retention.rs',
     'let new = replay(image, log.skip(count), 0, end - cut, step);',
     'let new = replay(image, log.skip(count), 0, end - cut - 1, step);', 'retention', 'checkpoint_preserves'),
    ('trim precedes checkpoint publication', 'retention.rs',
     '    files_validated && files_published && requested <= checkpoint\n',
     '    files_validated && requested <= checkpoint\n', 'retention', 'may_trim'),
    ('trim trusts an unvalidated image', 'retention.rs',
     '    files_validated && files_published && requested <= checkpoint\n',
     '    files_published && requested <= checkpoint\n', 'retention', 'may_trim'),
    ('trim uses an unselected checkpoint', 'retention.rs',
     '        && selected == checkpoint && select_op < trim_op\n}',
     '        && select_op < trim_op\n}', 'retention', 'may_trim'),
    ('journal deletes before selecting the image', 'retention.rs',
     '        && selected == checkpoint && select_op < trim_op\n}',
     '        && selected == checkpoint && trim_op < select_op\n}', 'retention', 'may_trim'),
    ('recovery trusts lost RAM progress', 'recovery.rs', '    checkpoint\n}', '    previous_ram\n}', 'recovery', 'replay_start'),
    ('stale sequence executes', 'admission.rs', 'request.sequence <= prior.sequence', 'request.sequence < prior.sequence', 'admission', 'admit'),
    ('install bypasses validation', 'admission.rs', 'if matches!(operation, Operation::Install) && !matches!(phase, Phase::Sealed)', 'if false && matches!(operation, Operation::Install) && !matches!(phase, Phase::Sealed)', 'admission', 'admit'),
    ('unknown releases migration protection', 'admission.rs', 'matches!(phase, Phase::Committed | Phase::Aborted) }', 'matches!(phase, Phase::Committed | Phase::Aborted | Phase::Unknown) }', 'admission', 'release_protection'),
    ('failed install becomes aborted', 'admission.rs', 'Operation::Install => if success { Phase::Committed } else { Phase::Unknown }', 'Operation::Install => if success { Phase::Committed } else { Phase::Aborted }', 'admission', 'completed'),
    ('timestamp equals dependency', 'coordinator.rs', 'if proposal <= dependency {', 'if proposal < dependency {', 'coordinator', 'prepare'),
    ('local install failure permits retry', 'coordinator.rs', 'if effects.install_local() != OK {\n        effects.quarantine();\n        return UNKNOWN;', 'if effects.install_local() != OK {\n        effects.quarantine();\n        return RETRY;', 'coordinator', 'coordinate'),
    ('remote validation omitted', 'coordinator.rs', '    effects.validate_remote()\n}', '    OK\n}', 'coordinator', 'prepare'),
    ('coordinator rejects all available attempts', 'coordinator.rs', '    let prepared = prepare(effects);', '    return RETRY;\n    let prepared = prepare(effects);', 'coordinator', 'coordinate'),
    ('2PC skips global lock barrier', 'two_phase.rs', '|| !self.all_locked() { return false; }', '|| false { return false; }', 'two_phase', 'Coordinator::record_prepared'),
    ('2PC commits without every Yes vote', 'two_phase.rs', 'if matches!(decision, Decision::Commit) && (self.refused || !self.all_prepared()) { return false; }', 'if false { return false; }', 'two_phase', 'Coordinator::record_decision'),
    ('2PC treats unsaved decision as authoritative', 'two_phase.rs', 'if !saved || matches!(decision, Decision::Pending) { return false; }', 'if matches!(decision, Decision::Pending) { return false; }', 'two_phase', 'Coordinator::record_decision'),
    ('2PC changes a saved decision', 'two_phase.rs', 'if !matches!(self.decision, Decision::Pending) { return same_decision(self.decision, decision); }', 'if false { return same_decision(self.decision, decision); }', 'two_phase', 'Coordinator::record_decision'),
    ('2PC releases prepared protection', 'two_phase.rs', '{ !matches!(phase, Phase::Committed) && !matches!(phase, Phase::Aborted) }', '{ !matches!(phase, Phase::Committed | Phase::Prepared) && !matches!(phase, Phase::Aborted) }', 'two_phase', 'retains_protection'),
    ('2PC permits autonomous prepared abort', 'two_phase.rs', '{ matches!(phase, Phase::Executing) || matches!(phase, Phase::Locked) }', '{ matches!(phase, Phase::Executing | Phase::Prepared) || matches!(phase, Phase::Locked) }', 'two_phase', 'may_abort_locally'),
    ('2PC acknowledges unsaved prepare', 'two_phase.rs', '{ if matches!(phase, Phase::Preparing) && saved { Phase::Prepared } else { phase } }', '{ if matches!(phase, Phase::Preparing) { Phase::Prepared } else { phase } }', 'two_phase', 'prepared'),
    ('2PC rejects every prepared transaction', 'two_phase.rs', 'if !self.refused && self.all_prepared() { Decision::Commit } else { Decision::Abort }', 'Decision::Abort', 'two_phase', 'Coordinator::proposed'),
]

def controls(run_proof, workers=1):
    def run_control(control):
        name, filename, before, after, module, function = control
        with tempfile.TemporaryDirectory(prefix='mako-upper-control-') as tmp:
            dest = Path(tmp)
            if filename == 'coordinator.rs':
                (dest/'src').mkdir()
                shutil.copy2(LEGACY/'legacy_coordinator.rs', dest/'src/coordinator.rs')
                (dest/'src/mod.rs').write_text('pub mod coordinator;\n')
            elif filename == 'retention.rs':
                (dest/'src').mkdir()
                shutil.copy2(RETENTION, dest/'src/retention.rs')
                (dest/'src/mod.rs').write_text('pub mod retention;\n')
            else:
                shutil.copytree(CORE, dest/'src')
            path = dest/'src'/filename
            source = path.read_text()
            if source.count(before) != 1:
                raise SystemExit(f'{name}: mutation site changed')
            path.write_text(source.replace(before,after))
            run_proof(name, 'src/mod.rs', cwd=dest, reject=True, module=module, function=function)
    # Each mutant has its own tree and verifier process. Await every submitted
    # result; parallel execution changes scheduling, never the required coverage.
    with ThreadPoolExecutor(max_workers=workers) as pool:
        list(pool.map(run_control, CONTROLS))


REGISTRY_CONTROLS = [
    ('replica intent completes without matching membership', '{ actual > expected && desired }', '{ actual > expected }', 'replica_complete'),
    ('replica intent ignores stale configuration', '{ (phase == ACTIVE || phase == DRAINING) && !pending && expected == actual }', '{ (phase == ACTIVE || phase == DRAINING) && !pending }', 'can_reconfigure'),
    ('registry retires with outstanding participants', '&& participants_complete && coordinators_complete }', '&& coordinators_complete }', 'retire'),
    ('registry admits new coordinators while draining', '{ phase == ACTIVE }\npub fn can_participate', '{ phase == ACTIVE || phase == DRAINING }\npub fn can_participate', 'can_coordinate'),
    ('registry removes owned ranges', '{ phase == DRAINING && !owns_ranges && !migration_active }', '{ phase == DRAINING && !migration_active }', 'seal'),
    ('registry accepts conflicting equal versions', '{ new > old || (new == old && same) }', '{ new >= old }', 'accept_version'),
]

RANGE_BRIDGE_CONTROLS = [
    ('range bridge forgets a selected transaction hold', 'src/cluster/transaction_range_bridge.rs',
     'pins.contains_key(t) && range.pins.contains_key(pins[t]) && range.pins[pins[t]].holding',
     'pins.contains_key(t)', ('transaction_range_bridge', 'selected_hold_has_pin')),
    ('range bridge ignores absent-key registrations', 'src/cluster/transaction_range_bridge.rs',
     '&& #[trigger] s.sessions[t].held.contains_key(key) ==>',
     '&& #[trigger] s.sessions[t].held.contains_key(key) && s.logical[key].value is Some ==>',
     ('transaction_range_bridge', 'selected_hold_has_pin')),
]

def registry_controls(run_proof):
    path=ROOT/'src/cluster/registry.rs'
    audit_file(path,path.read_text())
    for name,before,after,function in REGISTRY_CONTROLS:
        with tempfile.TemporaryDirectory(prefix='mako-registry-control-') as tmp:
            dest=Path(tmp)
            source=path.read_text()
            if source.count(before)!=1: raise SystemExit(f'{name}: mutation site changed')
            (dest/'registry.rs').write_text(source.replace(before,after))
            (dest/'lib.rs').write_text('pub mod registry;\n')
            run_proof(name,'lib.rs',cwd=dest,reject=True,module='registry',function=function)

# The upper gate verifies the production policy source without compiling or
# linking RocksDB. Concrete iterator/codec obligations have component tests.
HISTORY_CONTROLS = [
    ('history accepts conflicting replay', 'src/history_core.rs',
     '{ !present || exact_payload }', '{ true }', 'history_core', 'compatible_version'),
    ('history replaces current with a late older version', 'src/history_core.rs',
     'if old_exists && at_or_before(new, old) {', 'if false {', 'history_core', 'install'),
    ('history permits equal-time payload changes', 'src/history_core.rs',
     'if !compatible_version(present, exact_payload) {',
     'if false {', 'history_core', 'install'),
    ('history rejects every new version', 'src/history_core.rs',
     '} else { Install::Current }', '} else { Install::Conflict }', 'history_core', 'install'),
    ('history current fast path lacks a maximum invariant', 'verification/history_proofs.rs',
     '&& forall|t: Hlc| #[trigger] s.versions.contains_key(t) ==> le(t, c)',
     '&& true', 'history_proofs', 'visible_current_is_latest'),
    ('history overwrites an existing version payload', 'verification/history_proofs.rs',
     '!s.versions.contains_key(time) || s.versions[time] == payload',
     'true', 'history_proofs', 'insert_preserves_current_maximum'),
    ('history skips tombstones before selecting a version', 'verification/history_proofs.rs',
     '&& other != t ==> !le(t, other)',
     '&& other != t && s.versions[other].value is Some ==> !le(t, other)',
     'history_proofs', 'reverse_scan_is_latest'),
    ('vote without holding the row lock', 'src/history_core.rs',
     'locked && current == observed && current !=', 'current == observed && current !=',
     'history_core', 'can_vote'),
    ('vote on stale generation', 'src/history_core.rs',
     'current == observed && current !=', 'current !=', 'history_core', 'can_vote'),
    ('vote permits equal HLC', 'src/history_core.rs',
     '&& !at_or_before(new, old)', '&& at_or_before(old, new)', 'history_core', 'can_vote'),
    ('vote discards origin', 'src/history_core.rs',
     '&& !at_or_before(new, old)', '&& !at_or_before((new.0,new.1,0), (old.0,old.1,0))',
     'history_core', 'can_vote'),
    ('vote ignores previous deletion', 'verification/history_proofs.rs',
     'match s.current { None => (0, 0, 0), Some(t) => t }',
     'match s.current { None => (0, 0, 0), Some(t) => if s.versions[t].value is None { (0,0,0) } else { t } }',
     'history_proofs', 'admitted_is_strictly_newest'),
    ('generation wraps on overflow', 'src/history_core.rs',
     'if current == u64::MAX { None }', 'if current == u64::MAX { Some(0) }',
     'history_core', 'next_generation'),
    ('history mistakes unseen older bytes for replay', 'src/history_core.rs',
     'else { Install::Stale }', 'else { Install::Repeat }', 'history_core', 'install'),
    ('new position reuses an older row', 'src/history_core.rs',
     '} else if present && replay {', '} else if present {', 'history_core', 'install'),
    ('replay discards the epoch', 'verification/history_proofs.rs',
     'r.state.versions[t] == value && next == r', 'r.state.versions[t].value == value.value && next == r',
     'history_proofs', 'replay_is_exact'),
    ('replay discards the value or deletion', 'verification/history_proofs.rs',
     'r.state.versions[t] == value && next == r', 'r.state.versions[t].term == value.term && next == r',
     'history_proofs', 'replay_is_exact'),
    ('application forgets earlier versions', 'verification/history_proofs.rs',
     'state: insert(r.state, r.vote->Some_0.time, r.vote->Some_0.payload)',
     'state: insert(State { versions: Map::empty(), current: None }, r.vote->Some_0.time, r.vote->Some_0.payload)',
     'history_proofs', 'reservation_survives_decision'),
    ('prepare replaces unresolved reservation', 'verification/history_proofs.rs',
     'r.vote is None && admissible(', 'admissible(', 'history_proofs', 'reservation_survives_decision'),
    ('journal saves a different owner', 'verification/history_proofs.rs',
     '&& r.vote->Some_0.id == id', '&& true', 'history_proofs', 'saved_vote_matches_lock'),
    ('journal saves a different HLC', 'verification/history_proofs.rs',
     '&& r.vote->Some_0.time == t\n', '&& true\n', 'history_proofs', 'saved_vote_matches_lock'),
    ('journal saves different rows', 'verification/history_proofs.rs',
     '&& r.vote->Some_0.payload == value', '&& true', 'history_proofs', 'saved_vote_matches_lock'),
    ('decision before saving the vote', 'verification/history_proofs.rs',
     'Event::Commit => r.vote is Some && r.vote->Some_0.saved',
     'Event::Commit => r.vote is Some', 'history_proofs', 'decision_requires_saved_vote'),
    ('abort discards decided vote', 'verification/history_proofs.rs',
     '&& !r.vote->Some_0.decided', '&& true', 'history_proofs', 'reservation_survives_decision'),
]

def history_controls(run_proof, workers=1):
    def check(control):
        name, filename, before, after, module, function = control
        with tempfile.TemporaryDirectory(prefix='mako-history-control-') as tmp:
            dest = Path(tmp)
            (dest/'src').mkdir()
            shutil.copy2(HISTORY_ROOT/'src/history_core.rs', dest/'src/history_core.rs')
            shutil.copytree(HISTORY_ROOT/'verification', dest/'verification')
            path = dest/filename
            source = path.read_text()
            if source.count(before) != 1:
                raise SystemExit(f'{name}: mutation site changed')
            path.write_text(source.replace(before,after))
            run_proof(name, 'verification/history.rs', cwd=dest, reject=True,
                      module=module, function=function)
    with ThreadPoolExecutor(max_workers=workers) as pool:
        list(pool.map(check, HISTORY_CONTROLS))

# Vary the executable admission checks, leaving the policy and theorems intact.
BOOTSTRAP_CONTROLS = [
    ('unselected data discards a journal', 's.journal.is_some() || s.applied != 0', 's.applied != 0'),
    ('recreate a missing journal', 'return if s.marker && s.applied == 0', 'return if s.applied == 0'),
    ('ignore a foreign journal ID', 'if !same_id(data, j.id) || s.applied > j.commit', 'if s.applied > j.commit'),
    ('admit data ahead of commit', 'if !same_id(data, j.id) || s.applied > j.commit', 'if !same_id(data, j.id)'),
    ('treat marked data as ready', 'if !s.marker {\n        return if', 'if true {\n        return if'),
    ('accept a snapshot on bootstrap', 'if j.snapshot { return Step::Refuse; }', ''),
    ('recreate over an uncommitted tail', 'if j.sequence == 0 && j.entries == 0', 'if j.sequence == 0'),
    ('admit later writes', 'if s.direct && j.sequence == 1 && j.entries == 1', 'if s.direct && j.sequence == 1'),
    ('accept another vote', '&& j.vote == j.node && j.commit == 1\n        && j.first_term == 1 && j.first_noop\n    {',
     '&& j.commit == 1 && j.first_term == 1 && j.first_noop\n    {'),
    ('accept a nonempty first command', '&& j.first_noop\n    {', '\n    {'),
    ('append twice', 'return if s.applied == 0 { Step::ApplyFirst }', 'return if s.applied == 0 { Step::AppendFirst }'),
    ('give a learner a vote', 'return if s.direct { Step::AppendFirst } else { Step::Finish };',
     'return Step::AppendFirst;'),
]

def bootstrap_proof(run_proof, workers=1):
    run_proof('resumable-bootstrap', BOOTSTRAP_ENTRY, minimum=14)
    controls = [('src/bootstrap_core.rs', 'bootstrap_core', 'decide', *c) for c in BOOTSTRAP_CONTROLS]
    # Exercise the crash invariant and ranking argument independently of
    # the executable decision's equivalence to its specification.
    controls.extend([
        ('verification/bootstrap_proofs.rs', 'bootstrap_proofs', 'progress',
         'never remove the marker', 'Step::Finish => Disk { marker: false, ..s },', 'Step::Finish => s,'),
        ('verification/bootstrap_proofs.rs', 'bootstrap_proofs', 'safety',
         'discard the journal on apply', 'Disk { applied: 1, ..s }', 'Disk { applied: 1, journal: None, ..s }'),
        ('verification/bootstrap_proofs.rs', 'bootstrap_proofs', 'stable_admission',
         'mark an established database for creation', 'Step::Open | Step::Refuse => s,',
         'Step::Open | Step::Refuse => Disk { marker: true, ..s },'),
    ])
    def check(control):
        filename, module, function, name, before, after = control
        with tempfile.TemporaryDirectory(prefix='mako-bootstrap-control-') as tmp:
            dest = Path(tmp)
            for source_file in BOOTSTRAP_FILES:
                (dest/source_file).parent.mkdir(exist_ok=True)
                shutil.copy2(BOOTSTRAP_ROOT/source_file, dest/source_file)
            path = dest/filename
            source = path.read_text()
            if source.count(before) != 1:
                raise SystemExit(f'{name}: mutation site changed')
            path.write_text(source.replace(before, after))
            run_proof('bootstrap '+name, 'verification/bootstrap.rs', cwd=dest, reject=True,
                      module=module, function=function)
    with ThreadPoolExecutor(max_workers=workers) as pool:
        list(pool.map(check, controls))
