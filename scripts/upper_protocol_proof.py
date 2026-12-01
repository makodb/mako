#!/usr/bin/env python3
"""Source correspondence audit and semantic controls for the production core.

The native adapters remain trusted. This checks their entry points, not their
semantics. See docs/developer/upper-layer-contracts.md for that boundary.
"""
from pathlib import Path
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
ADAPTERS = {
    'crates/mako-runtime/src/scoped_reader.rs': ['claims: Arc<Claims>', 'id: ReaderId', 'origin: Origin', 'self.claims.check_reader(self.id, self.origin)', 'self.claims.release_reader(self.id, self.origin)', 'key.starts_with(self.scope.prefix())', 'table.warehouse == 0', 'BoundRequest::decode(request)', 'claim.scope != *self.scope()', 'pub(super) fn source_under(', 'registry.completed_source(self.id, self.origin, scope, true, true)', 'Action::ExcludeReaders { scope, .. }'],
    'crates/sto-core/src/protocol/reader_exclusion.rs': ['core::blocks_new_reader(', 'core::may_capture(', 'core::may_exempt(', 'core::may_request(', 'core::is_foreign_reader(', 'core::may_grant(', 'core::may_prepare(', 'core::may_release(', 'allocate(self.next, self.readers.len(), self.reader_capacity)', 'allocate(self.next, self.gates.len(), self.gate_capacity)', 'source.id == self.reader_id(**serial)', 'gate.source != source', 'if !self.readers.is_empty()', 'reader.origin != origin', 'gate.origin != origin', 'id.owner, id.incarnation, id.serial', 'self.recovery = Recovery::Failed', 'Recovery::Loading', 'pub fn begin_recovery('],
    'crates/sto-core/src/protocol/journal.rs': ['mod participant_codec;', '#[serde(with = "participant_codec")]', 'Record::PrepareWriter { rows, .. }', 'Record::PrepareExclusive { rows, .. }', 'p.reader_exclusion == record.excludes_readers()', 'participant.reader_exclusion != record.excludes_readers()', 'reader_exclusion: record.excludes_readers()', 'reader_exclusion: false', 'writer.mode != crate::protocol::write_reservations::Mode::Reserved', 'p.writer.as_ref() == record.writer()', 'participant.writer.as_ref() != record.writer()', 'writer: record.writer().cloned()', 'writer: None', 'core::finish(', 'core::retains_protection('],
    'crates/sto-core/src/protocol/journal/participant_codec.rs': ['serializer.serialize_tuple(1)?', 'tuple.serialize_element(&0u8)?', 'if p.connection_exclusion { 4u8 } else if p.reader_exclusion { 3u8 } else if p.writer.is_some() { 2u8 } else { 1u8 }', 'tuple.serialize_element(writer)?', 'p.rows.is_none() || p.receipt.is_some()', 'deserializer.deserialize_tuple(3, Decode)', '0 => Ok(None)', '1..=4 =>', 'if tag >= 2', 'reader_exclusion: tag >= 3', 'connection_exclusion: tag == 4', '(!p.connection_exclusion || p.reader_exclusion)', '!valid(&participant)', 'p.writer.is_none() || (p.rows.is_some() && p.receipt.is_none())', 'writer.mode == crate::protocol::write_reservations::Mode::Reserved', 'unknown participant tag'],
    'crates/sto-core/src/protocol/write_reservations.rs': ['core::overlaps(', 'core::compatible(', 'core::stronger(', 'core::may_change(', 'core::may_promote(', 'core::may_confirm_promotion(', 'core::may_revert_promotion(', 'core::promotion_is_final(', 'allocate(self.next, self.entries.len() - 1, self.capacity)', 'self.entries.remove(&id.serial)', 'entry.promotion = Promotion::Pending', 'entry.promotion = Promotion::Confirmed', 'entry.promotion = Promotion::Reverted', 'core::prepare(', 'core::renew(', 'core::uncertain(', 'core::may_cancel(', 'core::may_expire(', 'core::may_finish(', 'allocate(self.next, self.entries.len(), self.capacity)', 'Recovery::Loading', 'pub fn begin_recovery(', 'entry.lease.phase != Phase::Active', 'self.recovery = Recovery::Failed', 'if !self.is_ready()', 'entry.origin != origin', 'id.owner != self.owner', 'self.entries.insert(', 'pub fn check_reserved(', 'entry.scope != *scope', 'entry.mode != Mode::Reserved', '!core::promotion_is_final(entry.promotion)', '!core::may_change(entry.lease, id.incarnation, id.serial, now, healthy)'],
    'crates/mako-runtime/src/writer_claims.rs': ['registry: Mutex<State>', 'writers: Registry', 'readers: reader_exclusion::Registry', 'guards: BTreeMap<u64, Weak<Reader>>', 'state.readers.acquire_reader(', 'prior.upgrade()', 'Arc::downgrade(&reader)', 'state.readers.release_reader(id, origin, true)', 'state.readers.check_reader(', 'state.readers.begin_recovery()', 'state.readers.finish_recovery()', 'Registry::new(', 'crate::receiver::fresh_lease()', 'crate::prepared::IDLE_MILLIS', 'self.registry.lock()', 'self.started.elapsed()', 'protection.check()', 'r.acquire(', 'r.promote(', 'r.confirm_promotion(', 'r.revert_promotion(', 'held.id = id', 'held.promotion_pending = true', 'held.promotion_pending = false', 'r.renew(', 'state.writers.prepare(', 'registry.prepare(gate, origin, true, true)?', '(held.exclusion, &mut state.readers)', '(held.connection_exclusion, &mut state.connections)', 'state.readers.restore(', 'state.readers.finish(gate, origin, true)', 'state.failure = Some(error.clone())', 'held.exclusion', 'saved.phase != Phase::Active', 'saved.phase == Phase::Uncertain', 'cancel_before_effects(', 'finish(held.id, origin, true)', 'begin_recovery()', 'finish_recovery()', '.restore(origin, claim.scope.clone(), claim.mode)', 'pub(crate) fn exclude(', '.check_reserved(held.id, origin, &held.claim.scope, now, true)?', 'held.exclusion_source != source', 'state.readers.advance(gate, origin, true, true)?', 'reader.source_under(&state.readers, &held.claim.scope)?', '.request(origin, held.claim.scope.clone(), exemption, true, true)?', 'held.exclusion = Some(gate)', 'held.exclusion_source = source', 'Exclusion::Capacity => Ok(Admission::Capacity)'],
    'crates/mako-kv/src/scope.rs': ['write_reservations::Scope::new(', 'key.starts_with(self.prefix())', 'self.end().as_ref() == Some(key)', 'WriteAdmission::WriterBusy', 'WriteAdmission::SnapshotChanged', 'WriteAdmission::Capacity'],
    'crates/mako-kv/src/staged.rs': ['inner.sql_scope() != expected', 'inner.rollback().err().unwrap_or(error).with_transaction(id)', 'scope.check_point(table, key)', 'scope.check_range(table, lower, upper)', 'inner.admit_write_mode(mode)', 'crate::scope::admission_result(admission)', 'self.write_mode = Some(mode)', 'pub fn exclude_readers(', 'self.admit_write_mode(WriteMode::Reserved)?', 'inner.exclude_readers()'],
    'crates/mako-kv/src/staged/retained.rs': ['export_read_view()', 'inner.commit()', 'inner.rollback()', 'base.outcome()', 'self.changes.clear()', 'self.advance()', 'self.base.check()', 'self.base.begin_successor_mode(mode)?', 'StagedSession::capture_scoped(inner, self.state.limits, self.state.scope.clone())?', 'candidate.write_mode = Some(mode)', 'ErrorKind::UnknownCommit => None', 'ErrorKind::CommittedFailure => Some(Outcome::Commit)'],
    'crates/mako-kv/src/queued/reader.rs': ['mpsc::sync_channel::<Read>(1)', 'ticket.disconnect_kind = ErrorKind::IOError', 'thread.join()', 'held.lock()'],
    'crates/mako-runtime/src/retained_client.rs': ['Phase::Pending', 'Phase::Ready(outcome)', 'Phase::Failed(error.clone())', 'state.resources.take()', 'remotes.all(ReadViewAction::Check', 'remotes.all(ReadViewAction::Renew', 'remotes.successor_state(', 'protection.check()', 'protection.captured_route(', 'protection.segments(', 'pub(crate) fn exclusion_sources(', 'self.scope.as_ref() != Some(scope)', 'remotes.source_leases()', 'sources.keys().copied().collect::<Vec<_>>() != owners'],
    'crates/mako-kv/src/runtime/readers.rs': ['Weak<RetainedReadView>', 'ReadView for NativeReadView', '_cleanup: Arc<Cleanup>', 'self.require_successor()?;', 'candidate.capture_read_view().and_then(|()| candidate.admit_write_mode(mode))', 'Ok(admitted) => self.require_successor().and_then(', 'Ok(()) => Ok(candidate)', 'candidate.rollback()', 'self.inner.successor_state()', 'SuccessorState::WriterPending', 'SuccessorState::Changed', 'views[index].maintain(deadline)', 'thread.join()', 'Command::BindExclusionSource(self.inner.clone())'],
    'crates/mako-runtime/src/read_view.rs': ['reader: Option<Arc<crate::writer_claims::Reader>>', 'reader.point(&access, &key)?', 'reader.range(&access, &lower, &upper)?', 'reader.check(&view.protection)?', 'Registry::new(', 'registry.reserve(', 'registry.complete(', 'registry.get(', 'view.native.read_view_facts()', 'own_mutations: Mutex::new(None)', 'saved.is_some_and(|count| count != own_mutations)', 'registry.renew_with(', 'registry.close(', 'registry.sweep(', 'view.protection.check()', 'view.native.check_lifetime()', 'view.protection.point(', 'view.protection.range(', 'pub(crate) fn completed_reader(', 'self.own_mutations.lock().is_none()', 'reader.scope() != scope', 'reader.check(&self.protection)?'],
    'crates/mako-runtime/src/storage.rs': ['shared: Arc<ProtectionState>', 'self.shared.permit.check()', 'self.shared._pin', 'self.read_views.clear()'],
    'crates/sto-core/src/protocol/read_lease.rs': ['core::allocate(', 'core::live(', 'core::may_read(', 'core::complete(', 'core::renew(', 'core::may_close(', 'entry.origin != origin', 'now < self.now', 'id.owner != self.owner', 'self.entries.insert('],
    'crates/mako-runtime/src/replication.rs': ['host.change_membership_at(', 'host.read_barrier(', 'registry.receipts.get(', 'membership.snapshot()'],
    'crates/mako-runtime/src/membership.rs': ['core::accept_version(', 'core::can_coordinate(', 'core::can_participate(', 'store.epochs.cut()', 'store.epochs.drained(', 'e.unresolved()', 'crate::client::resolve_transaction('],
    'crates/mako-runtime/src/manager/registry.rs': ['core::allocate(', 'core::activate(', 'core::drain(', 'core::seal(', 'core::cancel(', 'core::retire(', 'self.log.save_registry(', 'actor.retirement_status(', 'core::can_reconfigure(', 'core::replica_complete('],
    'src/cluster/manager.rs': ['CoordinatorState::from_metadata(', 'self.metadata_gate()?', 'Operation::Receive', 'Request::Finish', 'wire::PUBLISH', 'self.host.can_migrate('],
    'crates/mako-runtime/src/manager/log.rs': ['impl StateMachine for Machine', 'batch.revision == state.revision', 'host.read_barrier(', 'ProposalStatus::Applied', 'file.sync_all()'],
    'crates/mako-runtime/src/gateway_protocol.rs': ['core::Request', 'core::COMMITTED'],
    'crates/mako-runtime/src/migration_ranges.rs': ['impl contract::RangeLocks for Provider', 'impl contract::RangeGuard for Guard', 'self.inner.enter()', 'active.io.point(', 'active.io.range('],
    'crates/mako-runtime/src/migration_storage.rs': ['crate::migration_ranges::scan(', 'crate::migration_ranges::point(', 'commit::coordinate(&mut effects)'],
    'src/cluster/runtime.rs': ['self.host.acquire_range(plan)', 'self.host.reset_ranges()', 'guard.drained()', 'guard.finish()'],
    'crates/mako-rocksdb/src/runtime.rs': ['RuntimeBackend::open_config_checked_with_peers(', 'self.0.begin()', 'self.0.resolve(id)'],
    'crates/mako-kv/src/runtime.rs': ['Command::CaptureReadView(scope)', 'scope.claim(crate::WriteMode::Shared).scope', 'tx.capture_scoped_read_view(scope)', 'client.begin(', '_cleanup: Arc<Cleanup>', '_cleanup: self._cleanup.clone()', '_cleanup: cleanup.clone()', 'begin_access(&self.shared, &self._cleanup, &self.readers, access)', 'self.begin_sql_scoped(SqlScope::new(table, Vec::new())?)', 'self.ensure_sql_read_view()?', 'self.admit_sql_mutation()?', 'self.call(Command::AdmitScoped(scope.claim(mode)))?', 'tx.admit_scoped_write(claim)', 'self.access.point(', 'self.access.range(', 'tx.get_routed(', 'tx.mutate_routed(', 'tx.scan_routed(', 'tx.commit()', 'client::resolve_transaction(', 'Command::ExcludeReaders => tx.exclude_readers().map(Response::Exclusion)', 'Command::BindExclusionSource(source) => tx.bind_exclusion_source(source).map(|()| Response::Unit)'],
    'crates/sto-masstree-api/src/native.rs': [
        'self.worker.phase(ParticipantPhase::Collecting)',
        'p.lock_writes()', 'p.validate()', 'p.install(time)',
        'self.worker.phase(ParticipantPhase::Validated)', 'self.worker.protocol.uncertain = true',
        'p.has_writes()', 'p.is_empty()', 'self.worker.database.view_facts(&cut)',
        'self.worker.protocol.sealed = Some(ParticipantPhase::Collecting)',
        'p.finish(commit && !sealed)', 't.inner.get_at(txn, w, key, cut)'],
    'crates/sto-masstree-api/src/native/read_view.rs': [
        'self.database.view_facts(&self.cut)', 'cut.facts()',
        'table.belongs_to(&self.database)', 'self.check_lifetime()',
        'mpsc::sync_channel::<Work>(128)', 'runtime.attach()', 'thread.join()',
        'snapshot_get(worker, &key, &cut)', '.snapshot_scan('],
    'crates/sto-masstree/src/rows/snapshots.rs': [
        'state: Mutex<State>', 'lane.installers.load(Ordering::SeqCst) != 0', 'state.pins.len() >= MAX_VIEWS',
        'self.clock.retain_from(*state.pins.values().min().unwrap())',
        'state.next_view.checked_add(1)', 'created <= self.catalog',
        'self.registry.clock.publication()', 'self.lane.gate.fence()',
        'self.lane.writers.fetch_sub(1, Ordering::SeqCst)', 'self.release()',
        'compare_exchange(0, CAPTURING, Ordering::SeqCst, Ordering::SeqCst)',
        'increment(&self.lane.installers)?', 'self.lane.gate.0.load(Ordering::SeqCst)',
        'self.lane.installers.fetch_sub(1, Ordering::SeqCst)',
        'fetch_update(Ordering::SeqCst, Ordering::SeqCst, |old| old.checked_add(1))'],
    'crates/sto-masstree/src/lib.rs': ['impl TObject for Adapter', 'cx.try_lock(', 'self.check_native(',
        '.install(', 'fn intents(', 'txn.visit_items('],
    'src/mako/storage/mtree_rows.cc': ['mako_row_read(', 'mako_row_check(', 'mako_row_lock(',
        'mako_write_prepare(', 'mako_row_install(', 'mako_row_unlock(',
        'mako_row_read_at(', 'mako_row_budget_retain_from(',
        'publication.compare_exchange_weak(publication, publication + 1)',
        'w->publication = r->publication', 'w->version = state >> 16',
        'snapshot_floor == UINT64_MAX', 'node->publication <= snapshot_floor'],
    'crates/sto-masstree/src/rows.rs': ['mako_rows_abi()', 'mako_rows_lookup_read(', 'mako_rows_lookup_copy(', 'mako_row_read(',
        'mako_row_lock(', 'mako_write_prepare(', 'mako_row_install(', 'mako_row_unlock(',
        'mako_row_read_at(', 'self.0.budget.writer_for(owner)?', 'self.store.arc().budget.writer_for(owner)?',
        '.start_install()', '.finish(result.is_ok() && disposition != 2)',
        'publication.finish(false)', 'cut.check(self.store.arc())'],
    'crates/sto-core/src/protocol/admission.rs': [
        'core::admit(', 'core::claim(', 'core::completed(',
        'self.last.as_ref() == Some(request) && self.response.is_some()'],
    'crates/sto-core/src/protocol/participant.rs': ['crate::protocol::verified::admission::release_protection(', 'self.session.transaction_id(&request)', 'self.engine.execute(&request, id,', 'self.engine.retain_uncertain()'],
    'crates/mako-runtime/src/receiver.rs': ['Lane::new(', 'prepared::transaction(&mut lane, request)', 'entry.unresolved()', 'store.writer_claims.begin_recovery()?', 'store.writer_claims.finish_recovery()?'],
    'crates/mako-runtime/src/prepared.rs': ['reader_claim: Option<Arc<crate::writer_claims::Reader>>', 'reader.action(&request.action)?', 'store.writer_claims.capture_reader(origin, scope, protection)', 'self.reader_claim.take()', 'self.reader_claim.clone()', 'reader.check(protection)?', 'impl ParticipantEngine for NativeEngine', 'outcome == Outcome::Commit', 'self.prepared_rows.as_ref().expect("committed export has frozen redo").len()', 'core::begin_prepare(', 'core::prepared(', 'core::finish(', 'Record::Prepare', 'Record::Complete', 'participant.prepared_rows(', 'store.journal.lookup(id)?', 'self.id = Some(id)', 'self.lease == transaction.member(store.owner).map(|member| member.lease)', 'Record::PrepareWriter', 'Record::PrepareExclusive', 'prepared.reader_exclusion', 'held.exclusion.is_some()', 'store.writer_claims.before_lock(', 'held.id != id', 'store.writer_claims.prepare(', 'store.writer_claims.restore(', 'store.writer_claims.acquire(', 'store.writer_claims.promote(', 'store.writer_claims.confirm_promotion(', 'store.writer_claims.revert_promotion(', 'held.promotion_pending', 'store.writer_claims.renew(', 'store.writer_claims.cancel(', 'store.writer_claims.finish(', 'self.finish_writer()?', 'self.staged_writes = true', '!write.key.starts_with(held.claim.scope.prefix())', 'self.captured_view = true', 'if aborted.is_ok() && !frozen', 'Duration::from_millis(IDLE_MILLIS)', 'Action::ExcludeReaders { owner, scope, source }', 'self.reader_claim.as_ref().is_none_or(|reader| reader.scope() != scope)', 'source.map(|id| store.read_views.get(id)).transpose()?', 'view.completed_reader(scope)', 'store.writer_claims.exclude(held, origin, *source, reader.as_deref(), protection)?'],
    'crates/mako-storage-masstree/src/lib.rs': ['impl api::ParticipantBackend for Participant',
        'self.0.prepared_rows(', 'self.0.validate()', 'self.0.install(',
        'self.0.capture_read_view()', 'self.0.check_read_view()', 'self.0.seal_read_view()',
        'self.0.export_read_view()', 'impl api::OwnedReadViewBackend for View'],
    'crates/sto-core/src/protocol/commit.rs': ['Coordinator::new(', 'coordinator.record_locked(', 'coordinator.record_prepared(', 'coordinator.record_decision(', 'coordinator.acknowledge('],
    'crates/mako-runtime/src/rpc.rs': ['impl sto_core::protocol::contracts::Transport for Network'],
    'crates/mako-runtime/src/client.rs': ['remote::Remotes', 'impl Effects for NativeEffects', 'commit::coordinate(&mut effects)', 'TransactionAction::Lock', 'TransactionAction::Prepare', 'Record::Begin', 'Record::Decide', 'self.cancel_unprepared(', 'store.release_quarantine(id)', 'self.store.quarantine_transaction(', 'self.registration = Some(transaction.clone())', 'pub fn admit_scoped_write(', 'this.remotes.read_view_admission(&owners)?', 'Action::AcquireWriter', 'this.retract_writer_claims(&acquired)?', 'Action::CancelWriter', 'this.promote_writer_claims(claim)', 'self.revert_writer_promotions(&promoted)?', 'Action::ConfirmWriterPromotion', 'Action::RevertWriterPromotion', 'owners != self.remotes.owners()', 'this.writer_claim = Some(claim)', 'this.writer_admitted || this.writes', 'let started = Instant::now()', 'started.elapsed() >= Duration::from_millis(crate::prepared::IDLE_MILLIS / 2)', 'pub fn bind_exclusion_source(', 'Arc::ptr_eq(prior, &source)', 'this.accessed || this.writes', 'source.exclusion_sources(scope, owners)?', 'this.exclusion_source = Some((source, sources))', 'pub fn exclude_readers(', 'this.read_scope.as_ref() != Some(&claim.scope)', 'this.remotes.exclude_readers(owners, &claim.scope, sources)?'],
    'crates/mako-runtime/src/gateway.rs': ['client.run(', 'transaction.gateway_receipt('],
    'crates/mako-runtime/src/log.rs': ['impl<C: Into<Mode>> Journal for Log<C>', 'Mode::Local', 'Mode::Raft', 'journal::transition(', 'binding.host.propose(', 'ProposalStatus::Applied', 'journal::acknowledge(', 'recovery::materialized_replay(', 'recovery::materialized_checkpoint(', 'self.flush_locked('],
    'crates/mako-runtime/src/log/materialization.rs': ['recovery::materialization_batch(', 'application.apply_batches(', 'gate.materialization.clear()'],
    'crates/mako-runtime/src/application.rs': ['result.validate(owner, durable)?', 'journal::transition('],
    'crates/sto-core/src/protocol/wire.rs': ['read_view::same_view(', 'read_view::same_successor(', 'AcquireWriter {', 'CancelWriter {', 'WriterClaim(', 'ExcludeReaders {', 'ReaderExclusion(', 'source.is_none_or(|source| source.owner == *owner && source.incarnation != 0 && source.serial != 0)'],
    'crates/sto-core/src/protocol/remote.rs': ['pub fn capture_scoped_read_view(', 'Action::CaptureScopedReadView { owner, scope: scope.clone() }', 'Round::new(', 'round.record_capture(', 'round.begin_validation()', 'round.record_check(', 'round.ready()', 'self.call(owner, ReadViewAction::CheckSuccessor, timeout)', 'check.is_successor(own_mutations)', 'check.captured_epoch != check.current_epoch', 'pub fn read_view_admission(', 'Admission::SnapshotChanged', 'Admission::WriterBusy', 'owners != self.owners()', 'pub fn exclude_readers(', 'sources.keys().copied().collect::<Vec<_>>() != owners', 'id.owner != owner || id.incarnation == 0 || id.serial == 0', 'Value::ReaderExclusion(reply)', 'Admission::Capacity => admission = Admission::Capacity', 'Admission::Pending if admission != Admission::Capacity', 'pub fn source_leases('],
    'crates/mako-storage-rocksdb/src/lane.rs': ['self.active()?.read_view_facts()', 'api::ReadViewCheck {'],
    'crates/sto-rocksdb/src/transaction.rs': ['range.reservations.load(Ordering::Acquire)', 'range.generation.load(Ordering::Acquire)', 'epoch.load(Ordering::Acquire)', 'retained.has_writes()', 'self.check_read_view_lifetime()'],
    'crates/sto-rocksdb/src/read_view.rs': ['self.db.ensure_distributed()', 'self.check_lifetime()', 'self.db.range.writer_reservations()', 'self.db.range.generation.load(Ordering::Acquire)', 'self.db.epoch.load(Ordering::Acquire)'],
    'crates/mako-storage-rocksdb/src/read_view.rs': ['self.view.read_view_facts()', 'api::ReadViewCheck {'],
    'crates/sto-rocksdb/src/checkpoint.rs': ['rocks.checkpoint(', 'sync_tree(', 'crate::directory::publish(', 'file.sync_all()', 'fs::rename('],
    'crates/sto-rocksdb/src/directory.rs': ['file.sync_all()', 'fs::rename(', 'publish_link('],
    'crates/raft-host/src/durable.rs': ['self.log.journal.persist(raw)?'],
    'crates/raft-host/src/local.rs': ['disk.journal.persist(', 'ProposalStatus::Applied', 'self.0.machine.apply(', 'raft_core::retention::may_trim('],
    'crates/mako-runtime/src/gateway_client.rs': ['crate::gateway_protocol::GatewayClient'],
}

# Certified SQL views cannot be replaced by relaxed historical reads. These
# checks bind the tested guards to their owners; they do not prove HLC history.
ADAPTERS['crates/mako-kv/src/runtime.rs'].extend([
    'if !matches!(self.access, TableScope::Raw)',
    'SQL sessions require certified read views',
    'tx.set_read_snapshot(snapshot)',
])
ADAPTERS['crates/mako-runtime/src/client.rs'].extend([
    '|| self.read_view_requested',
    'if this.read_snapshot.is_some()',
    'historical reads cannot capture a certified view',
])
ADAPTERS['crates/mako-runtime/src/prepared.rs'].extend([
    'self.staged_writes || self.captured_view',
    'if self.snapshot_only',
    'snapshot participant cannot prepare',
])

# Connection membership reuses the lease lifecycle and scoped admission core.
# These are trusted adapter correspondence checks, not a proof of composition
# or of the native log's non-pinning authority implementation.
ADAPTERS.update({
    'crates/mako-runtime/src/connection_lease.rs': [
        'Mutex<Registry<Arc<Connection>>>', 'store.connection_authority(protection)?',
        'store.writer_claims.capture_connection(origin, reader, protection)?',
        'registry.reserve(origin, payload, now, LEASE_MILLIS)',
        'registry.complete(raw(id), origin, outcome, now, true)',
        'registry.get(raw(id), now, true)', 'registry.renew_with(',
        'registry.close(raw(id), now)', 'connection.check()?',
    ],
    'crates/mako-runtime/src/scoped_connection.rs': [
        'self.claims.check_connection(self.id, self.origin)',
        'self.claims.release_connection(self.id, self.origin)',
    ],
    'crates/mako-runtime/src/retained_connection.rs': [
        'Phase::Pending', 'Phase::Ready(outcome)', 'Phase::Failed(error.clone())',
        'state.resources.take()', 'authority.check()',
        'remotes.all(ConnectionLeaseAction::Check',
        'remotes.all(ConnectionLeaseAction::Renew',
        'state.try_lock()', 'Self::fail(state, error)',
    ],
    'crates/sto-core/src/protocol/remote_connection.rs': [
        'owners != self.owners()', 'self.call(owner, Action::ExportConnectionLease { owner })?',
        'id.owner != owner || id.incarnation == 0 || id.serial == 0',
        'Reply::ConnectionLease(reply) if reply.id == *id',
        'ConnectionLeaseAction::Close',
    ],
})
ADAPTERS['crates/mako-runtime/src/storage.rs'].extend([
    'protection.shared.permit.authority()', 'Arc::ptr_eq(&protection.shared.fault, &self.fault)',
    'status.group != self.group', 'status.term != self.term.unwrap_or(0)',
    'self.connections.clear()',
])
ADAPTERS['crates/mako-runtime/src/writer_claims.rs'].extend([
    'reader.origin != origin', 'state.connections.acquire_reader(',
    'state.connections.check_reader(', 'state.connections.release_reader(',
    'state.connections.begin_recovery()?', 'state.connections.finish_recovery()?',
])
ADAPTERS['crates/mako-runtime/src/prepared.rs'].extend([
    'exported_connection: Option<ConnectionLeaseId>',
    'store.connections.complete(connection, self.writer_origin(), outcome)',
    'self.exported_connection = Some(connection)', '!self.captured_view || self.reader_claim.is_none()',
])
ADAPTERS['crates/mako-runtime/src/receiver.rs'].append('store.connections.clear()')
ADAPTERS['crates/mako-runtime/src/client.rs'].extend([
    'this.remotes.export_connections(owners)?', 'connection.activate(outcome)',
    'connection.activate(Outcome::Abort)', 'connection.abandon_pending()',
])
ADAPTERS['crates/mako-kv/src/runtime.rs'].extend([
    'connection.inner.invalidate(', 'self.readers.register_connection(&inner)?',
    'tx.export_connection().map(Response::Connection)',
])
ADAPTERS['crates/mako-kv/src/runtime/readers.rs'].extend([
    'Weak<RetainedConnection>', 'ConnectionLease for NativeConnection',
    'Maintained::Connection', 'connection.maintain(deadline)',
])

# Both exclusion registries use the same verified decisions. Their native
# composition, freeze order and original-source binding remain trusted and
# have separate failure/recovery histories. These checks locate that code.
ADAPTERS.update({
    'crates/mako-runtime/src/connection_exclusion.rs': [
        'held.claim.mode != Mode::Reserved || held.promotion_pending',
        'state.readers.state(actual, origin)?', 'actual.phase != Phase::Active',
        'held.connection_source != source',
        'state.connections.advance(gate, origin, true, true)?',
        'connection.source_under(&state.connections, &held.claim.scope)?',
        'state.connections.request(origin, held.claim.scope.clone(), exemption, true, true,)?',
        'held.connection_exclusion = Some(gate)', 'held.connection_source = source',
    ],
    'crates/mako-runtime/src/connection_exclusion_client.rs': [
        'Arc::ptr_eq(prior, &source)', 'this.accessed || this.writes || this.writer_claim.is_some()',
        'source.exclusion_sources(scope, owners)?', 'this.connection_source = Some((source, sources))',
        'let readers = self.exclude_readers()?', 'readers != Admission::Granted',
        'this.remotes.exclude_connections(owners, scope, sources)?',
        'started.elapsed() >= Duration::from_millis(crate::prepared::IDLE_MILLIS / 2)',
    ],
})
ADAPTERS['crates/sto-core/src/protocol/journal.rs'].extend([
    'Record::PrepareConnectionExclusive { rows, .. }',
    'p.connection_exclusion == record.excludes_connections()',
    'participant.connection_exclusion != record.excludes_connections()',
    'connection_exclusion: record.excludes_connections()', 'connection_exclusion: false',
    '!participant_codec::valid(p)',
])
ADAPTERS['crates/mako-runtime/src/writer_claims.rs'].extend([
    'self.connection_exclusion.is_some() && self.exclusion.is_none()',
    'held.check_exclusion_shape()?', 'connection_exclusion && !reader_exclusion',
    'state.connections.restore(origin, claim.scope.clone())?',
    'state.connections.state(gate, origin)?', 'state.connections.finish(gate, origin, true)?',
])
ADAPTERS['crates/mako-runtime/src/scoped_connection.rs'].append(
    'registry.completed_source(self.id, self.origin, scope, true, true)')
ADAPTERS['crates/mako-runtime/src/scoped_reader.rs'].append('Action::ExcludeConnections { scope, .. }')
ADAPTERS['crates/mako-runtime/src/prepared.rs'].extend([
    'Record::PrepareConnectionExclusive', 'prepared.connection_exclusion && !prepared.reader_exclusion',
    'prepared.reader_exclusion, prepared.connection_exclusion',
    'held.connection_exclusion.is_some()', 'saved prepared ownership differs from retained ownership',
    'source.map(|id| store.connections.get(id)).transpose()?', 'connection.claim()',
    'store.writer_claims.exclude_connections(held, origin, *source, claim, protection)?',
])
ADAPTERS['crates/mako-runtime/src/retained_connection.rs'].extend([
    'self.scope != *scope', '.source_leases(owners)?',
    'Self::operate(&mut state, ConnectionLeaseAction::Check, Instant::now() + self.timeout,)?',
])
ADAPTERS['crates/sto-core/src/protocol/remote_connection.rs'].extend([
    'sources.keys().copied().collect::<Vec<_>>() != owners',
    'Value::ConnectionExclusion(reply)', 'Action::ExcludeConnections',
    'Admission::Capacity => admission = Admission::Capacity',
    'Admission::Pending if admission != Admission::Capacity',
    'self.peers.keys().copied().collect::<Vec<_>>() != owners',
])
ADAPTERS['crates/sto-core/src/protocol/wire.rs'].extend([
    'pub const VERSION: u32 = 6', 'ExcludeConnections {', 'ConnectionExclusion(',
])
ADAPTERS['crates/mako-kv/src/runtime.rs'].extend([
    'self.admitted != Some(WriteMode::Reserved)', 'tx.bind_connection_source(source)',
    'tx.exclude_connections().map(Response::Exclusion)',
])
ADAPTERS['crates/mako-kv/src/runtime/readers.rs'].extend([
    'fn begin_session(', 'Command::BindConnectionSource(self.inner.clone())',
])
ADAPTERS['crates/mako-kv/src/staged.rs'].extend([
    'Self::capture_scoped(source.begin_session()?, limits, Some(scope))',
    'inner.exclude_connections()',
])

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
    expected = {'admission','commit','contracts','epoch','journal','participant','range_lock','read_lease','reader_exclusion','redo','remote','wire','write_reservations','verified'}
    stripped = parent.replace('#![forbid(unsafe_code)]','')
    stripped = stripped.replace('#[allow(clippy::too_many_arguments)]\npub mod verified;', 'pub mod verified;')
    if set(re.findall(r'pub mod (\w+);',stripped)) != expected or re.sub(r'pub mod \w+;', '', stripped).strip():
        raise SystemExit('STO protocol module declarations changed')
    if 'mod coordinator' in parent or 'legacy_coordinator' in root:
        raise SystemExit('Historical coordinator reentered production')


def audit():
    audit_configuration()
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
    ('sibling alias inherits original writer exemption', 'reader_exclusion.rs',
     '    overlap && !owned_source\n        && !(same_origin && (reader_alias == 0 || reader_alias == writer_alias))\n}',
     '    overlap && !owned_source && !same_origin\n}',
     'reader_exclusion', 'is_foreign_alias_reader'),
    ('new alias borrows a sibling pending gate', 'reader_exclusion.rs',
     '    overlap && !(same_origin && reader_alias == writer_alias)\n}',
     '    overlap && !same_origin\n}',
     'reader_exclusion', 'blocks_new_alias_reader'),
    ('reader capture ignores pending exclusion', 'reader_exclusion.rs',
     '    ready && healthy && !blocked\n}', '    ready && healthy\n}',
     'reader_exclusion', 'may_capture'),
    ('reader exclusion grants while foreign readers remain', 'reader_exclusion.rs',
     '    matches!(phase, Phase::Active) && healthy && reserved && foreign_readers == 0\n}',
     '    matches!(phase, Phase::Active) && healthy && reserved\n}',
     'reader_exclusion', 'may_grant'),
    ('reader exclusion prepares pending ownership', 'reader_exclusion.rs',
     '    matches!(phase, Phase::Active) && granted && healthy && reserved\n}',
     '    matches!(phase, Phase::Active) && healthy && reserved\n}',
     'reader_exclusion', 'may_prepare'),
    ('reader exclusion exempts an unconfirmed source', 'reader_exclusion.rs',
     '    ready && healthy && exact_source && completed\n}',
     '    ready && healthy && exact_source\n}', 'reader_exclusion', 'may_exempt'),
    ('reader exclusion releases a live physical holder', 'reader_exclusion.rs',
     '    exact_owner && physically_finished\n}', '    exact_owner\n}',
     'reader_exclusion', 'may_release'),
    ('writer promotion reverts confirmed ownership', 'write_reservation.rs',
     '(Mode::Reserved, Promotion::Pending) | (Mode::Shared, Promotion::Reverted))',
     '(Mode::Reserved, Promotion::Pending | Promotion::Confirmed) | (Mode::Shared, Promotion::Reverted))',
     'write_reservation', 'may_revert_promotion'),
    ('writer promotion prepares provisional ownership', 'write_reservation.rs',
     '!matches!(promotion, Promotion::Pending)\n}', 'true\n}',
     'write_reservation', 'promotion_is_final'),
    ('writer promotion ignores expired or frozen ownership', 'write_reservation.rs',
     'let live = may_change(l, incarnation, serial, now, healthy);',
     'let live = true;', 'write_reservation', 'may_promote'),
    ('writer reservation ignores different key bytes', 'write_reservation.rs',
     'if prefix[i] != key[i] { return false; }',
     'if prefix[i] != key[i] { return true; }', 'write_reservation', 'is_prefix'),
    ('writer reservation refuses equal prefixes', 'write_reservation.rs',
     'if prefix.len() > key.len() { return false; }',
     'if prefix.len() >= key.len() { return false; }', 'write_reservation', 'is_prefix'),
    ('writer reservation admits competing reserved writers', 'write_reservation.rs',
     'same_origin || !scopes_overlap || matches!((left, right), (Mode::Shared, Mode::Shared))',
     'true || same_origin || !scopes_overlap || matches!((left, right), (Mode::Shared, Mode::Shared))',
     'write_reservation', 'compatible'),
    ('writer reservation silently downgrades an existing claim', 'write_reservation.rs',
     'if matches!(current, Mode::Reserved) || matches!(requested, Mode::Reserved)',
     'if matches!(requested, Mode::Reserved)', 'write_reservation', 'stronger'),
    ('writer reservation expires a prepared or uncertain claim', 'write_reservation.rs',
     '&& matches!(l.phase, Phase::Active) && now >= l.deadline && participant_cancelled',
     '&& now >= l.deadline && participant_cancelled', 'write_reservation', 'may_expire'),
    ('writer reservation releases unknown physical completion', 'write_reservation.rs',
     '&& physically_confirmed\n}', '&& true\n}', 'write_reservation', 'may_finish'),
    ('writer reservation cancels a prepared claim as partial admission', 'write_reservation.rs',
     '&& matches!(l.phase, Phase::Active) && before_effects',
     '&& before_effects', 'write_reservation', 'may_cancel'),
    ('materialization skips a log position', 'recovery.rs', '    materialized < u64::MAX && first == materialized + 1\n        && first <= last && last <= applied\n}', '    materialized < u64::MAX\n        && first <= last && last <= applied\n}', 'recovery', 'materialization_batch'),
    ('materialization publishes unapplied effects', 'recovery.rs', '    materialized < u64::MAX && first == materialized + 1\n        && first <= last && last <= applied\n}', '    materialized < u64::MAX && first == materialized + 1\n        && first <= last\n}', 'recovery', 'materialization_batch'),
    ('checkpoint accepts a lagging RocksDB image', 'recovery.rs', '    validated && materialized == applied\n}', '    validated && materialized <= applied\n}', 'recovery', 'materialized_checkpoint'),
    ('recovery accepts materialization beyond commitment', 'recovery.rs', '    if materialized <= committed { Some(materialized) } else { None }\n}', '    Some(materialized)\n}', 'recovery', 'materialized_replay'),
    ('checkpoint ignores row cut', 'recovery.rs', '    paused && row_cut == applied && metadata_cut == applied\n        && saved_prepares == required_prepares\n}', '    paused && metadata_cut == applied\n        && saved_prepares == required_prepares\n}', 'recovery', 'checkpoint_ready'),
    ('checkpoint forgets prepared obligations', 'recovery.rs', '    paused && row_cut == applied && metadata_cut == applied\n        && saved_prepares == required_prepares\n}', '    paused && row_cut == applied && metadata_cut == applied\n}', 'recovery', 'checkpoint_ready'),
    ('checkpoint runs across publication', 'recovery.rs', '    paused && row_cut == applied && metadata_cut == applied\n        && saved_prepares == required_prepares\n}', '    row_cut == applied && metadata_cut == applied\n        && saved_prepares == required_prepares\n}', 'recovery', 'checkpoint_ready'),
    ('trim precedes checkpoint publication', 'recovery.rs', '    files_validated && files_published && requested <= checkpoint\n}', '    files_validated && requested <= checkpoint\n}', 'recovery', 'may_trim'),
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
    ('read view ignores a changed generation', 'read_view.rs',
     'captured_generation == current_generation && captured_epoch == current_epoch && writers == 0',
     'captured_epoch == current_epoch && writers == 0', 'read_view', 'same_view'),
    ('read view ignores a changed incarnation', 'read_view.rs',
     'captured_generation == current_generation && captured_epoch == current_epoch && writers == 0',
     'captured_generation == current_generation && writers == 0', 'read_view', 'same_view'),
    ('read view accepts an outstanding writer', 'read_view.rs',
     'captured_generation == current_generation && captured_epoch == current_epoch && writers == 0',
     'captured_generation == current_generation && captured_epoch == current_epoch', 'read_view', 'same_view'),
    ('completed reader overlooks foreign publications', 'read_view.rs',
     'same_view(captured_generation + own_mutations, current_generation,',
     'same_view(current_generation, current_generation,', 'read_view', 'same_successor'),
    ('completed reader accepts an overflowing publication count', 'read_view.rs',
     'if own_mutations > u64::MAX - captured_generation { return false; }',
     'if own_mutations > u64::MAX - captured_generation { return true; }', 'read_view', 'same_successor'),
    ('completed reader refuses every unchanged successor', 'read_view.rs',
     'same_view(captured_generation + own_mutations, current_generation,\n        captured_epoch, current_epoch, writers)',
     'false', 'read_view', 'same_successor'),
    ('read view checks before all captures', 'read_view.rs',
     'if self.failed || self.validating || !self.all_captured() {',
     'if self.failed || self.validating {', 'read_view', 'Round::begin_validation'),
    ('read view accepts a failed check', 'read_view.rs',
     'if self.failed || !self.validating || !current',
     'if self.failed || !self.validating', 'read_view', 'Round::record_check'),
    ('read view refuses every complete capture', 'read_view.rs',
     'self.validating = true;\n        true',
     'self.failed = true;\n        false', 'read_view', 'Round::begin_validation'),
    ('read view publishes before every check', 'read_view.rs',
     'if self.members[i] != 2 { return false; }',
     'if false { return false; }', 'read_view', 'Round::ready'),
    ('read lease remains live at its deadline', 'read_lease.rs',
     '        && now < l.deadline\n}', '        && now <= l.deadline\n}', 'read_lease', 'live'),
    ('read lease accepts another incarnation', 'read_lease.rs',
     'l.incarnation == incarnation && l.serial == serial\n        && now < l.deadline',
     'l.serial == serial\n        && now < l.deadline', 'read_lease', 'live'),
    ('read lease exposes a pending participant', 'read_lease.rs',
     '&& matches!(l.phase, Phase::Committed | Phase::Aborted)', '&& true', 'read_lease', 'may_read'),
    ('read lease renews without healthy authority', 'read_lease.rs',
     'if !live(l, incarnation, serial, now) || !healthy',
     'if !live(l, incarnation, serial, now)', 'read_lease', 'renew'),
    ('read lease renewal shortens its deadline', 'read_lease.rs',
     '|| deadline < l.deadline || deadline <= now', '|| deadline <= now', 'read_lease', 'renew'),
    ('read lease accepts an unconfirmed terminal', 'read_lease.rs',
     'if !live(l, incarnation, serial, now) || !confirmed',
     'if !live(l, incarnation, serial, now)', 'read_lease', 'complete'),
    ('read lease changes a confirmed terminal', 'read_lease.rs',
     '|| (!matches!(l.phase, Phase::Pending) && !same)',
     '|| false', 'read_lease', 'complete'),
    ('read lease closes another serial', 'read_lease.rs',
     '&& serial == l.serial\n}', '&& true\n}', 'read_lease', 'may_close'),
    ('read lease reuses a serial', 'read_lease.rs',
     'Some(next + 1)\n}', 'Some(next)\n}', 'read_lease', 'allocate'),
]

def controls(run_proof):
    for name, filename, before, after, module, function in CONTROLS:
        with tempfile.TemporaryDirectory(prefix='mako-upper-control-') as tmp:
            dest = Path(tmp)
            if filename == 'coordinator.rs':
                (dest/'src').mkdir()
                shutil.copy2(LEGACY/'legacy_coordinator.rs', dest/'src/coordinator.rs')
                (dest/'src/mod.rs').write_text('pub mod coordinator;\n')
            elif function == 'may_trim':
                (dest/'src').mkdir()
                shutil.copy2(RETENTION, dest/'src/recovery.rs')
                (dest/'src/mod.rs').write_text('pub mod recovery;\n')
            else:
                shutil.copytree(CORE, dest/'src')
            path = dest/'src'/filename
            source = path.read_text()
            if source.count(before) != 1:
                raise SystemExit(f'{name}: mutation site changed')
            path.write_text(source.replace(before,after))
            run_proof(name, 'src/mod.rs', cwd=dest, reject=True, module=module, function=function)


REGISTRY_CONTROLS = [
    ('replica intent completes without matching membership', '{ actual > expected && desired }', '{ actual > expected }', 'replica_complete'),
    ('replica intent ignores stale configuration', '{ (phase == ACTIVE || phase == DRAINING) && !pending && expected == actual }', '{ (phase == ACTIVE || phase == DRAINING) && !pending }', 'can_reconfigure'),
    ('registry retires with outstanding participants', '&& participants_complete && coordinators_complete }', '&& coordinators_complete }', 'retire'),
    ('registry admits new coordinators while draining', '{ phase == ACTIVE }\npub fn can_participate', '{ phase == ACTIVE || phase == DRAINING }\npub fn can_participate', 'can_coordinate'),
    ('registry removes owned ranges', '{ phase == DRAINING && !owns_ranges && !migration_active }', '{ phase == DRAINING && !migration_active }', 'seal'),
    ('registry accepts conflicting equal versions', '{ new > old || (new == old && same) }', '{ new >= old }', 'accept_version'),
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
