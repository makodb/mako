#!/usr/bin/env python3
"""Source correspondence audit and semantic controls for the production core.

The native adapters remain trusted. This checks their entry points, not their
semantics. See docs/developer/upper-layer-contracts.md for that boundary.
"""
from pathlib import Path
from dataclasses import dataclass
import ast
import re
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
CREATION_CORE = 'crates/sto-rocksdb/src/creation_core.rs'
BOOTSTRAP_FILES = ('src/bootstrap_core.rs', 'verification/bootstrap.rs', 'verification/bootstrap_proofs.rs',
                   'verification/bootstrap_prefix.rs')
ADAPTERS = {
    'crates/mako-runtime/src/replication.rs': [
        'host.change_membership_before(', 'host.status().term, *expected_index, desired, deadline,',
        'Err(raft_host::AdmissionError::Unknown)', 'proposal.wait_until(deadline)',
        'self.membership_confirmation_index >= self.index', 'self.membership_confirmed > self.voters.len() / 2',
        'self.membership_confirmed <= self.voters.len()', 'host.read_barrier(', 'registry.receipts.get(', 'membership.snapshot()'],
    'crates/mako-runtime/src/membership.rs': ['core::accept_version(', 'core::can_coordinate(', 'core::can_participate(', 'store.epochs.cut()', 'store.epochs.drained(', 'e.unresolved()', 'crate::client::resolve_transaction('],
    'crates/mako-runtime/src/manager/registry.rs': ['core::allocate(', 'core::activate(', 'core::drain(', 'core::seal(', 'core::cancel(', 'core::retire(', 'self.log.save_registry(', 'actor.retirement_status(', 'core::can_reconfigure(', 'core::replica_complete(',
        'self.registry()?.receipts.values().any(|r| { r.pending() && matches!(r.request.action, Action::Replica { id, .. } if id == owner)'],
    'src/cluster/manager.rs': ['CoordinatorState::from_metadata(', 'self.metadata_gate()?', 'Operation::Receive', 'Request::Finish', 'wire::PUBLISH', 'self.host.can_migrate('],
    'crates/mako-runtime/src/manager/log.rs': ['impl StateMachine for Machine', 'batch.revision == state.revision',
        'state.registry_write != proposal.position', '.filter(|r| r.pending())',
        'host.read_barrier(', 'ProposalStatus::Applied', 'file.sync_all()'],
    'crates/mako-runtime/src/gateway_protocol.rs': ['core::Request', 'core::COMMITTED',
        'Message::NumberedGateway {', 'acknowledged: prepared.sequence - 1,'],
    'crates/mako-runtime/src/migration_ranges.rs': ['impl contract::RangeLocks for Provider', 'impl contract::RangeGuard for Guard', 'self.inner.enter()', 'active.io.point(', 'active.io.range('],
    'crates/mako-runtime/src/migration_storage.rs': ['crate::migration_ranges::scan(', 'crate::migration_ranges::point(', 'commit::coordinate(&mut effects)', '.prepared_rows_for(transaction.id, transaction.commit_time)'],
    'crates/mako-runtime/src/migration.rs': ['Message::Capture { owner, payload }',
        'frozen && source == owner && timestamp.is_valid()', 'global_distributed().reserve()'],
    'crates/mako-runtime/src/migration_metadata.rs': ['final_copy_generation(store.owner, value)',
        'store.history.copied(generation, value.commit_time.timestamp())'],
    'src/cluster/runtime_durability.rs': ['crate::durable_kv::decode_record(value)',
        'Operation::Complete { plan, cleanup: false } if plan.destination == owner'],
    'crates/mako-runtime/src/scan.rs': ['store.history.check_route(access, timestamp)?'],
    'src/cluster/runtime.rs': ['self.host.acquire_range(plan)', 'self.host.reset_ranges()', 'guard.drained()', 'guard.finish()'],
    'crates/mako-rocksdb/src/lib.rs': ['self.db.check_admission(session)?', 'self.db.check_admission(&**session).err()', 'check(session.authority())'],
    'crates/mako-rocksdb/src/error.rs': ['Self::new(ErrorKind::TryAgain, "read interrupted, try again")'],
    'crates/mako-rocksdb/src/backend.rs': ['lease.check_registration().map_err(crate::runtime::convert)?',
        'lease.check().map_err(crate::runtime::convert)?', 'self.set_read_snapshot(pin.check_registration()?)'],
    'crates/mako-rocksdb/src/snapshot.rs': ['self.check_admission(&*session)', 'session.rollback()',
        'self.backend.begin_snapshot(lease)?', 'session.bind_snapshot(lease)',
        'let token = SnapshotToken::capture(self, Some(at)); token.registration()?', 'token.registration().err()',
        'lease.check_registration()?; Ok(lease)', 'self.lease.as_ref().map_err(Clone::clone)?.check()',
        'e.kind() == ErrorKind::SnapshotTooOld', 'results.into_iter().map(|_| Err(error.clone())).collect()'],
    'crates/mako-rocksdb/src/runtime.rs': ['tx.authority()', 'authority: Option<u64>', 'client.begin(', 'tx.get_routed(', 'tx.mutate_routed(', 'tx.scan_routed(', 'tx.commit()', 'client::resolve_transaction(',
        'file_exists(&sidecar.join("ADOPTING"))?', '!managed || pending',
        'let index = self.0.start_lane(&mode)?', 'client.begin_snapshot('],
    'crates/sto-masstree-api/src/native.rs': [
        'self.worker.phase(ParticipantPhase::Collecting)',
        'p.lock_writes()', 'p.validate()', 'p.install(time)',
        'self.worker.phase(ParticipantPhase::Validated)', 'self.worker.protocol.uncertain = true'],
    'crates/sto-masstree/src/lib.rs': ['impl TObject for Adapter', 'cx.try_lock(', 'self.check_native(',
        '.install(', 'fn intents(', 'txn.visit_items(', 'row.read_through(None, Some(visibility), false, source.timestamp())',
        'prior.metadata != Some(source) || prior.value != value', 'return Err(CONFLICTING_REPLAY)'],
    'src/mako/storage/mtree_rows.cc': ['mako_row_read(', 'mako_row_check(', 'mako_row_lock(',
        'mako_write_prepare(', 'mako_row_install(', 'mako_row_unlock(', 'time.timestamp > v->through',
        'if (!(node->commit_time.timestamp > floor))', 'tail = prune(r, floor)', 'discard(prune(r, floor))'],
    'crates/sto-masstree/src/rows.rs': ['mako_rows_abi()', 'mako_rows_lookup_read(', 'mako_rows_lookup_copy(', 'mako_row_read(',
        'mako_row_lock(', 'mako_write_prepare(', 'mako_row_install(', 'mako_row_unlock('],
    'crates/sto-core/src/protocol/admission.rs': [
        'core::admit(', 'core::claim(', 'core::completed(',
        'sessions::claim_attempt(', 'sessions::on_lease(',
        'self.last.as_ref() == Some(request) && self.response.is_some()'],
    'crates/sto-core/src/protocol/remote.rs': [
        'Message::OpenNumberedStream {', 'Message::OpenStream {',
        'self.select(owner)?; Ok((&self.peers[&owner].endpoint, &self.network, self.timeout))'],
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
        'leases.crosses_participant(id.incarnation, live.ack)', 'self.crosses_participant(session, u64::MAX)',
        'policy::close(leases.running(session), book.unfinished(entries, session, u64::MAX),)',
        'if !leases.due(book, entries, session, time)',
        'policy::sealable(logged, number, Limits::MAX_WINDOW)', 'policy::sealable(live.ack, n, Limits::MAX_WINDOW)'],
    'crates/sto-core/src/protocol/journal/memory.rs': [
        'self.sessions.command(', 'self.sessions.publish(', 'running.reserve(', 'running.retain_participant(',
        'pin.pending_prefix(&state.sessions)?', 'running.reserve_read(&state.sessions, &state.entries, id, ack, term)'],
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
        'pin.pending_prefix(&binding.state.index.lock().sessions)?',
        'receive.try_recv().is_ok()', 'sessions.expire_up_to(BATCH)', 'thread.join()'],
    'crates/sto-core/src/protocol/epoch.rs': ['Epochs::new(1)', 'state.enter()', '.cut()', '.drained(cut)', 'state.release(self.epoch)'],
    'crates/sto-core/src/protocol/range_lock.rs': ['policy::ordinary_access(', 'policy::current(', 'policy::enter_io(', 'policy::exit_io(', 'policy::finishable(', 'policy::reset('],
    'crates/mako-runtime/src/receiver.rs': ['Lane::new(', 'prepared::transaction(&mut lane, request)', 'entry.unresolved()', 'lane.engine_mut().restore(id)', 'lane.claimed_id(', 'sessions.check_packet(', 'lane.claim_attempt('],
    'crates/mako-runtime/src/prepared.rs': ['impl ParticipantEngine for NativeEngine', 'admission::historical_prepare(', 'admission::historical_operation(', 'Action::SnapshotBegin', 'core::begin_prepare(', 'core::prepared(', 'core::finish(', 'store.journal.lookup(id)?', 'Record::Prepare', 'Record::Complete', '.prepared_rows_for(transaction.id, transaction.commit_time)',
        'sessions.retain_participant(id)?', 'self.pin_participant(&store, id)?', 'self.participant_pin.take()'],
    'crates/mako-storage-masstree/src/lib.rs': ['impl api::ParticipantBackend for Participant', 'self.native.validate()', 'redo::sort(&mut rows)', 'self.certificate.claim.unnamed', '.votes.register(id, commit_time, rows)', 'self.certificate.claim.vote = None', 'self.native.install(', 'self.1.check(id, rows)',
        'self.1.is_empty()', 'self.native.advance_history_retention_floor(cutoff)'],
    'crates/mako-storage-api/src/model.rs': ['.get(&(row.key, commit_time.timestamp()))',
        'prior == commit_time && *bytes == row.value', 'kind: ErrorKind::Corruption'],
    'crates/sto-core/src/protocol/commit.rs': ['driver::coordinate(&mut adapter, count)', 'impl<E: Effects> driver::Effects for Adapter', 'self.effects.lock(', 'self.effects.register()', 'self.effects.prepare(', 'self.effects.decide(', 'self.effects.complete(', 'self.effects.abort_unprepared('],
    'crates/mako-runtime/src/rpc.rs': ['impl sto_core::protocol::contracts::Transport for Network'],
    'crates/mako-runtime/src/client.rs': ['remote::Remotes', 'admission::historical_attempt(', 'admission::historical_route(', 'snapshot.belongs_to(&self.store)', 'this.check_read_snapshot()?', 'self.with_protection(|this| this.routed_target(schema, table, key))?', 'self.get(&target, key)', 'self.fence_after_failure(false)', 'self.fence_after_failure(registered)', 'let registered = effects.registered', 'self.retain_snapshot = !registered && (self.wrote || !self.store.local_history())', 'impl Effects for NativeEffects', 'commit::coordinate(&mut effects)', 'TransactionAction::Lock', 'TransactionAction::Prepare', 'Record::Begin', 'Record::Decide'],
    'crates/mako-runtime/src/gateway.rs': ['client.run(', 'transaction.gateway_receipt('],
    'crates/mako-runtime/src/log.rs': ['impl<C: Into<Mode>> Journal for Log<C>', 'Mode::Local', 'Mode::Raft', 'journal::preflight(', 'index.check_unowned(rows)?', '.check_prepare(record.transaction().id, rows)', 'index.journal(', 'binding.host.propose(', 'ProposalStatus::Applied', 'journal::acknowledge(', 'recovery::materialized_replay(', 'recovery::materialized_checkpoint(', 'self.flush_locked(',
        'ownership::bind(', 'config.create = binding.creating()', 'self.flush().map_err(ownership::application_error)?',
        'fn reuses_materialized_tip(&self) -> bool', 'self.install_checkpoint(path, p, true)',
        'self.persistent.complete_bootstrap(journal)', 'fn recovery_origin(', 'self.checkpoint_index(path, p)?',
        'index.sessions.check_receipt(session, request)?', 'let (binding, term) = self.authority()?; let answer = binding.state.gateway_receipt(session, request)?; binding.leads(&binding.state.gate.lock(), term)?',
        'raft_host::retention::collapse(', 'index.fingerprints.split_off(&p.index)',
        'sto_rocksdb::history::above_cutoff(', 'self.apply_history(', 'image.position == self.index.lock().position', 'gate.handoff_readers == 0',
        'gate.history_pending.is_none()', 'binding.state.history.handoff(term, joined)',
        'image.history != live.history', 'index.check_history(mark)?',
        'image.sessions != live.sessions', 'image.clock_floor != live.clock_floor',
        'image.transactions != live.transactions', 'image.receipts != live.receipts',
        'image.matches_range(&live, first, image.position.index)?',
        'member.is_none() && (p != shared || entry.data() != Some(bytes))',
        'Scope::Database(id) => group::envelope(id, &command)', 'history::check_pending(&mut gate, term)?',
        'matches!(expiry_start, ExpiryStart::WithDriver) && state.running.is_some()'],
    'crates/mako-runtime/src/history/shard.rs': ['remotes.snapshot_peer(owner)?', 'peers.started.elapsed()',
        'p.time == at && p.remote == Some(pin.lease)', 'peer.endpoint != endpoint',
        'book.active_term(pin.id, at)? != protection.authority()', 'peer.send(PinAction::Check(peer.pin))?',
        'limit.min(peer.send(PinAction::Check(peer.pin))?)', 'Ok((pin, book.max_age()))',
        'peers.started.elapsed() >= limit', 'self.registry.0.lock().pins.remove(&self.id)',
        'book.check_grant(generation, at)?', 'book.pins.remove(&pin.id)'],
    'crates/mako-runtime/src/history.rs': ['sto_rocksdb::history::choose_cutoff(', 'book.expire()', 'self.pins.insert(id, pin)',
        'sto_rocksdb::history::grant_readable(', 'global_distributed().observe(state.cutoff)', 'peers.check()?',
        'pub fn check(&self) -> Result<()> { self.check_pins(true) }',
        'pub fn check_registration(&self) -> Result<()> { self.check_pins(false) }',
        'self.check_local()?; self.check_remote_age(peers, limit)?',
        'native != Some(expected)', 'fingerprint(self.position, self.previous)',
        'sto_rocksdb::history::routed_receipt(', 'crate::log::group::envelope(id, &command)',
        'fingerprint(shared, self.previous)', 'self.fingerprint()? != self.digest',
        'index >= base && receipt(index)? != expected', 'receipt(index - 1)?.1 != self.previous'],
    'crates/mako-runtime/src/log_history.rs': ['sto_rocksdb::history::accept_cutoff(', 'index.oldest_unfinished()', 'state.history.advance(', 'binding.host.propose(term, bytes, false)', 'self.persistent.apply_history(',
        'previous: index.predecessor(p.into())?', 'digest: change.fingerprint()', 'data.refresh_history()', 'data.flush_history()', 'self.wait_for_install(gate, false)?',
        'binding.route(retained.command()?)', 'route: member.map(|id| (id, shared.index))',
        'sto_rocksdb::history::installations_idle(self.persistent.history_idle(), self.accelerated, self.engine.votes_idle(),)',
        'while !self.installations_idle() || (replacing && gate.active != 0)', 'table.tree.collect_history(cutoff)'],
    'crates/mako-runtime/src/log_rebuild.rs': ['index.check_history(check.history_evidence()',
        'journal.enrolled(token.descriptor()?)', 'journal.prefix(token.floor)',
        'prefix(&index, committed)? != expected_digest', 'if verified != committed'],
    'crates/mako-runtime/src/log_ownership.rs': ['JournalInspection::check_allocation(', 'JournalInspection::check_local_allocation(',
        'if may_create && joining(mode) && !controller.join("CURRENT").try_exists().map_err(storage)? && path.join("CURRENT").try_exists().map_err(storage)?',
        'if joining(mode) && path.join("CURRENT").try_exists().map_err(storage)?',
        'crate::node::standalone_lease(path, may_create)?', 'Directory::acquire(path, may_create)',
        'let root = data_parent(path)?', 'controller = controller.canonicalize().map_err(storage)?',
        'if !bootstrap_core::history_allowed(position.index, history.is_some())',
        'JournalInspection::require_no_allocation(root).map_err(journal_error)?',
        'check_allocation(mode, application.initial_state_id().map_err(engine)?, &bootstrap, )?; if unbound { application.bind_creation(',
        'schema.table_specs()', 'single_settings(owner, schema, identity)?', 'saved.check(&request, pending)', 'bootstrap.plan_data(create)',
        'let mut journal = inspect_journal(mode, placement, seed, database)?;',
        'cut.index == applied && cut.index == live.index && cut.term == live.term',
        'journal.verify_checkpoint_files(native_header).map_err(journal_error)?;',
        'data.evidence.linked_checkpoint_rows(path)', 'journal.verify_materialized_tip(cut, &rows).map_err(journal_error)?;',
        'image.metadata_tables().map_err(data_error)?', 'journal.verify_checkpoint_files(|name| tables.contains(name))',
        'journal.plan_open(bootstrap, database, applied)',
        'bootstrap.require_new_journal(&id, head.position.index)', 'JournalBinding::plan_create(&bootstrap, root, &id, p.index)',
        'application.bind_creation(&record.settings)', 'view.has_rows()', 'application.has_rows()', 'head.verify(', 'journal.verify_applied_receipts(',
        'journal.commands(cut, self.position.index)', 'command.data().is_some_and(|bytes| bytes.starts_with(Retained::TAG))',
        'reader.check_receipts(base, position.into())', 'self.history.digest == journal.prefix(at)',
        'live.verify_same_contents(&data)', 'staged.verify_same_contents(&data)'],
    'crates/mako-runtime/src/log_seed.rs': ['application.pending_import()', 'application.begin_import(source)',
        'scan(&tables, |_, tree, after| worker.checkpoint_page(tree, after, 128).map_err(engine), |_| Err(nonempty())',
        'application.bootstrap(rows)', 'copied != Some(source) || saved != Some(source)', 'application.finish_import(source)'],
    'crates/mako-runtime/src/manager.rs': ['self.worker.take()', 'self.log.shutdown()', 'self.observer.take()', 'self.manager.shutdown()'],
    'crates/mako-runtime/src/node.rs': ['lease.try_lock_shared()', 'let open = inspect(', 'config.storage_identity()?', 'log.start_backing(',
        'expiry_start: crate::log::ExpiryStart::AfterListener', 'store.history.configure(history_scope, history)', 'node.collector = Some(crate::log::history::Collector::start(',
        'self.collector.take()'],
    'crates/mako-mongodb/src/storage.rs': ['enrollment.inspect()?', 'private.private()?', 'Database::replicated(enrollment.config.clone(), inspected)?', 'enrollment.finish()?'],
    'crates/mako-mongodb/src/storage/backend/raft/enrollment.rs': ['sto_rocksdb::control_path(&documents)',
        'JournalInspection::require_no_allocation(&self.config.directory)',
        'first.check(&request, true)', 'Sha256::digest(body).as_slice() != sum', '.plan_data(bootstrap.is_some())',
        'fs::rename(next, pending)?', 'Directory::acquire(path, create)?', 'record.settings == expected.settings',
        'directory.check_unpublished(group, None, layout, &Placement::Local)?', 'data.check_bootstrap(None)?',
        'super::inspect(data, &self.config, bootstrap)?', 'db.finish_creation(None)?', 'fs::rename(self.root.join(CREATING), self.root.join(COMPLETE))?'],
    'crates/mako-mongodb/src/storage/backend/raft.rs': ['JournalInspection::check_allocation(config, &bootstrap)',
        '.map_err(replay_error)?', 'bootstrap.plan_data(false)', 'JournalBinding::plan_create(&bootstrap, &config.directory, &id, p.index)',
        'journal.plan_open(&bootstrap, &id, p.index)', 'journal.verify_applied(', 'self.db.finish_creation(Some(journal))', 'config.create = binding.creating()'],
    'crates/mako-runtime/src/log/group.rs': ['ownership::inspect_pair(', 'if log.group() != group',
        'apply_payload(local, p, entry, body, Some(id))', 'head.history.belongs_to(id, log.committed_index())',
        'sto_rocksdb::history::latest_change(', 'saved.route == Some((id, index))',
        'JournalBinding::plan_create(&bootstrap, ownership::settings(&config).0, &expected, 0)',
        'bootstrap.require_new_journal(&binding(ids)?, ownership::Head::read(view)?.position.index)', 'view.has_rows()',
        'state.flush()', 'publication.seal(&ids, journal)', 'state.persistent.complete_bootstrap(journal)', 'publication.finish()',
        'if result.is_err() { host.shutdown()', 'app.log.shutdown()'],
    'crates/mako-runtime/src/log/group/checkpoint.rs': ['let cut = self.inspect(path, p, &cursor)?', 'state.publish(&image(path, member.id), member.position)?',
        'index.history.belongs_to(self.id, shared.index)', 'member.verify_history(&checkpoint, p)', 'member.verify_history(&index, p)'],
    'crates/mako-runtime/src/node/group.rs': ['Directory::acquire(path, !has_log)', 'directory.check_unpublished(',
        'crate::log::history::Collector::start_members(', 'self.collector.take()',
        '.with_parent(PENDING)', 'Inspection::finishing_member(', 'Inspection::creating(',
        'recovery::new_id()', 'record.first.check(&first, pending)', 'Sha256::digest(encode(&(&self.first, &self.ids))?)',
        'Sha256::digest(body).as_slice() != sum', 'bootstrap.plan_data(create)', 'data.check_bootstrap(Some(&tables))',
        'write_pending(&root, &manifest.bytes()?, false)', 'write_pending(&self.root, &self.record.bytes()?, true)',
        'group::journal_identity(', 'group::check_unbound(',
        'check_allocation(&mut mode, seed, &bootstrap)?; fs::create_dir_all(root.join("databases"))',
        'group::inspect(', 'fs::rename(self.root.join(PENDING), self.root.join("GROUP"))'],
    'crates/mako-storage-api/src/lib.rs': ['fn bootstrap_pending(&self) -> Result<bool>', 'fn complete_bootstrap('],
    'crates/mako-storage-rocksdb/src/persistent.rs': ['.visit_distributed_metadata(visit)', '.distributed_metadata_value(key)', '.bootstrap_distributed(', '.apply_distributed_batch(', 'fn complete_bootstrap(', 'fn bootstrap_pending(',
        '.record_history(', 'self.0.refresh_history()', 'self.0.flush_history()'],
    'crates/mako-rocksdb-store/src/lib.rs': ['Some(local) => local.write(self, batch)', 'let result = self.flushed().map(drop)',
        'let _manual = owner.before_compaction()?; let mut options = rocksdb::CompactOptions::default(); options.set_allow_write_stall(true)',
        'options.set_allow_write_stall(true); options.set_wait(true)',
        'self.db.flush_cfs_opt(', 'write.set_sync(matches!(durability, Durability::Sync | Durability::Journal))', 'write.disable_wal(durability == Durability::None)', 'path.join("CURRENT").try_exists()?', 'options.set_wait(true)'],
    'crates/mako-rocksdb-store/src/local.rs': ['options.set_atomic_flush(true)', 'options.set_max_total_wal_size(u64::MAX)',
        'const FAMILY_BYTES: usize = 64 << 20', 'const DRAIN: usize = Self::FAMILY_BYTES / 2',
        'WriteBufferManager::new_write_buffer_manager(4 * Self::FAMILY_BYTES, false)',
        'avoid_flush_during_shutdown=true;max_bgerror_resume_count=0', 'options.set_write_buffer_manager(&buffers)',
        'self.flush_families()?', 'state.barrier = Some(barrier)', 'state.barrier = None',
        'options.set_max_background_jobs(3)', 'self.0.manual.fetch_sub(1, Ordering::Release)',
        'if guard.as_ref().is_none_or(|state| state.barrier.is_none()) { self.flush_families()?; }',
        'Some(local) => Ok(cutoff.min(local.lock()?.covered))', 'else { self.sync_wal()?; }'],
    'crates/mako-rocksdb-store/src/cloud.rs': ['Lease::acquire(', 'mark_dirty(&dirty)?', 'cloud.flush()?', 'Self::reopen_s3(root, &name, base, metadata)?', 'compare_families(families, found)?', 'rows.next().transpose()?.is_some()', 'sync(&cloud.path)?', 'sync(root)?'],
    'crates/sto-rocksdb/src/recovery.rs': ['directory::check_adoption(',
        'crate::distributed::has_rows(&self.rocks)', 'crate::checkpoint::validate_contents(',
        'if !directory.pending()? || directory.creation()?', 'directory.creation()?.as_ref() != Some(expected)',
        'expected.has_parent(name)', 'fs::read(&path).map_err(Error::required)? != contents', 'self.check_bootstrap(tables)?',
        'fn bootstrap_pending(', 'fn database_id(', 'directory::pending(', 'fn new_id(', 'self.directory.recover_cloud(&self.evidence.rocks.native, base)?'],
    'src/deptran/raft/store/src/journal/inspection.rs': ['lock(&path, false)?', 'if database.is_some() && path.try_exists()?', 'base.get(crate::base::KEY_SNAP)?', 'Recovered::read(&base, &id, stream)?'],
    'src/deptran/raft/store/src/images.rs': ['fs.sync_dir(dir)?; crash_point("image.dirsync"); Ok(name)'],
    'src/deptran/raft/store/src/journal.rs': ['Journal::create_bound(', 'journal.flush()', 'staging::claim(parent, &name, database.as_deref())', 'staging::pin_base(&side)', 'staging::publish(&side, path)', 'if base.get(KEY_DATABASE)?.is_some()', 'if create && journal.sequence != 0',
        'fs::create_dir(side.join("images"))', 'RocksBase::placed_journal(&side.join("base"), true, sync, &fresh)',
        'None => vec![0]', 'base::load_header(base, identity, u16::MAX)?',
        'for row in base::entries(base, state.snap_index, true)?', 'if term > state.hard.term',
        'validate_command(raw).map_err(invalid)?', 'state.hard.commit < state.snap_index || state.hard.commit > last',
        'rows.next().ok_or_else(|| invalid("short journal range"))??', 'if base.rows()?.next().transpose()?.is_some()',
        'Op::Put(KEY_DATABASE.to_vec(), database.to_vec())', 'base::ops_for(&initial, 0, &mut 0, &mut ops)', 'base.persist(&ops)?',
        'validate_record(&self.state, last, record)?', 'self.base.persist(&ops)',
        'self.save(&mut record, CheckpointMarkers::default(), false)', 'self.save(&mut record, markers, false)',
        'self.save(&mut record, CheckpointMarkers::default(), defer)',
        'let result = if defer { self.base.append_unforced(&ops) } else { self.base.persist(&ops) }'],
    'src/deptran/raft/store/src/journal/staging.rs': ['fs::read(&owner)? != id', 'pin(&item.path().join("IDENTITY"))? != Some(id)',
        'if !discard_private(&side, id)?', 'File::create_new(side.join(OWNER))?', 'fs::remove_file(side.join(OWNER))?', 'fs::rename(side, path)'],
    'src/deptran/raft/store/src/base.rs': ['Op::Put(KEY_HARD.to_vec(), v)', 'Op::Put(entry_key(from + k as u64), v)',
        'Op::Put(KEY_C.to_vec(), seq.to_le_bytes().to_vec())', 'if all { b"e".to_vec() } else { entry_key(expect) }',
        'base.entries(&start)?', "if k.len() != 9 || k[0] != b'e'", 'if index != expect'],
    'src/deptran/raft/store/src/rocks.rs': ['wopts.disable_wal(sync_writes && !journal)', 'wopts.set_sync(sync_writes && journal)',
        'self.db.write_opt(batch, &self.wopts)', 'options.set_wait(self.sync_writes || self.journal)', 'iterator.status().map_err(read_error)?',
        'let mut options = FlushOptions::default(); options.set_wait(false); db.flush_opt(&options)',
        'options.set_manual_wal_flush(false)', 'avoid_flush_during_recovery=false',
        'if !self.local_journal || !self.sync_writes || self.wal.is_none()', 'self.db.write(Self::batch(ops))',
        'fn checkpoint_barrier(', 'self.db.flush_wal(true)', 'options.set_iterate_upper_bound(b"f")',
        'self.db.iterator_opt(mode, options)', 'db.flush_wal(true).map_err(io::Error::other)?'],
    'src/deptran/raft/store/src/journal/placement.rs': ['fn publish(', 'f.write_all(FORMAT)?', 'publish_file(path, BINDING, &marker)?', 'file.sync_all()?', 'fs::rename(tmp, root.join(name))?'],
    'crates/raft-host/src/lib.rs': ['pub use raft_core::retention;', 'fn complete_bootstrap(', 'fn recovery_origin(', 'fn reuses_materialized_tip(&self) -> bool { false }'],
    'crates/raft-host/src/creation.rs': ['Membership::bootstrap(cfg.peers.clone())', 'NewGroup::allocate()?.id()',
        'journal_path(&cfg.directory, root)?', 'relative(&path, &root)', 'relative(&target, &resolved_directory(&root)?)',
        'NewGroup::recorded(self.group, directory)', 'crate::wire::encode(&(self.setting, self.namespace, &self.placement))',
        'crate::wire::encode(&(&self.voters, &self.local))', 'settings: saved.view(&self.saved)', 'request: requested.view(&self.request)',
        'crate::wire::encode(&(self.sync, &self.path, &self.application))', 'self.saved.settings()?',
        'saved.check_format()?', 'self.check_format()?', 'self.format != crate::durable::AUTHORITY_FORMAT',
        'self.request.settings()?', 'bootstrap_core::decide(Disk {', 'id: &self.database', 'pin: self.pin.as_ref().map(|p| p.as_slice())',
        'self.decide(create, None, 0, None)?', 'self.decide(false, Some(data), applied, None)? == Step::CreateJournal'],
    'crates/raft-host/src/inspection.rs': ['durable::NewGroup::pending(config, Some(database), Some(&verified.header))?',
        'members.address_change(config).is_some()', 'self.check_position(view, machine)?',
        'self.verify_checkpoint_files(|name| name.ends_with(".sst") && !linked_rows.contains(name))?;',
        'self.verify_checkpoint().map_err(&error)?;', 'checkpoint(cut, path)',
        'if applied != expected || self.materialized_tip != Some(expected) || !machine.reuses_materialized_tip() { image.verify_recovery()?; }',
        'membership_core::may_replay(self.recovery, applied.index, state.hard.commit)',
        'applied.index >= state.snap_index && term_at(view, applied.index)? != Some(applied.term)',
        'self.step != Step::Open', 'machine.recovery_position()? != Position::default()',
        'self.verified.replay(self.reader.view(), &self.verified.history, machine)',
        'std::fs::symlink_metadata(durable::allocation_path(directory)?)',
        'let reserved = durable::NewGroup::pending(config, Some(&bootstrap.database), None)?.map(|allocation| allocation.id())',
        'if !crate::bootstrap_core::check_reservation(reserved, bootstrap.saved.group)',
        'bootstrap.require_new_journal(data, applied)?', 'bootstrap.saved.allocation(directory)',
        'requested_create: config.create', 'bootstrap.decide(self.requested_create, Some(data), applied, Some(journal))?',
        'native: crate::journal_identity(&config.directory)?', 'membership: self.verified.membership.index',
        'self.request != target || direct != self.request.direct() || cfg.create != self.creating()', 'direct != header.direct_founder()', 'let count = (view.last() - state.snap_index) as usize', 'entries: count',
        'view.entry(state.snap_index + 1)', 'e.command() == [0]', 'for row in view.entries(state.snap_index, view.last())?',
        'row.term == 0 || row.term < prior || row.term > state.hard.term', 'membership.successor(&next, at)',
        'let saved = history.append(at, bytes)', 'for row in view.entries(after, applied.index)',
        'compare(p.index, p.term, digest)?', 'if config.create && reader.sequence() != 0', 'machine.recovery_origin(',
        'self.verified.replay(self.reader.view(), &self.verified.history, machine)'],
    'crates/raft-host/src/offline.rs': ['self.checked.replay(self.disk.journal.view(), &self.checked.history, machine)'],
    'crates/raft-host/src/runtime.rs': ['plan.check_start(&cfg, &placement, false)?', 'Opened::start(cfg, &placement, binding)?',
        'let applied = disk.replay(&checked, machine)?',
        'machine.complete_bootstrap(crate::journal_identity(&cfg.directory)?)?', 'opened.readdress(cfg, &*machine)?',
        'crate::retention::publish_cut(', 'crate::retention::may_trim(',
        'raft_core::retention::discarded(', 'crate::retention::covered_reply(',
        'crate::retention::admit(', 'self.log_usage().due()', 'self.learner_checkpoint_floor()',
        '!self.waiting_for_promotion(self.applied.index)'],
    'crates/mako-runtime/src/log/materialization.rs': ['recovery::materialization_batch(', 'application.apply_batches(', 'gate.materialization.clear()'],
    'crates/mako-runtime/src/application.rs': ['result.validate(owner, durable, receipts)?', 'receipts.check(self.base, self.position)?',
        'self.first != base.max(1)', 'prior.checked_add(1) != Some(index) || term > receipt.0',
        '(index, term) != (position.index, position.term)', 'for index in first.max(1)..=last',
        'saved.is_none() || saved != other.fingerprint(index)?', 'application.visit_metadata(',
        '.metadata_value(&receipt_key(index))', 'self.fingerprint(position.index)? != Some((position.term, fingerprint))', 'entry.validate(owner, durable)?', 'journal::transition(', 'self.own(id)', 'result.own(id)', 'self.sessions.record(', 'result.sessions.restore(', 'self.session_metadata(', 'self.publish_session(', 'raft_host::retention::valid_span('],
    'crates/sto-rocksdb/src/checkpoint.rs': ['rocks.checkpoint(', 'sync_tree(', 'crate::directory::publish(', 'file.sync_all()', 'fs::rename(',
        'self.ensure_import_complete()?', 'crate::distributed::read_import(rocks)?.is_some()',
        'rocks.activate_history(rocks.history_mark())?', 'self.compare_current(&rocks, expected)?',
        'verify_same_contents(&staged, &offered)?', 'self.snapshot.scan_versions::<Error>(',
        'if !version.retired(self.cutoff)', 'if shared_rows { continue; }',
        'if self.families != other.families || self.cutoff != other.cutoff { return None; }',
        'self.snapshot.linked_row_tables(&other.snapshot, crate::layout::META)',
        'let shared_rows = self.linked_row_tables(&other).is_some();',
        'self.digest(first, shared_rows)? != other.digest(first, shared_rows)?',
        'rocks.get(FORMAT)?.as_deref() != Some(expected_format.as_slice())'],
    'crates/sto-rocksdb/src/history.rs': ['snapshot.read(table, key, at)', 'snapshot.visit(table, start, end, reverse, at,', 'if let Some(value) = version.value',
        'history_core::choose_cutoff(', 'history_core::accept_cutoff(', 'history_core::above_cutoff(', 'history_core::native_low(history_core::pack(stamp(cutoff)))', 'history_core::readable(', 'check_read(current, at)?',
        'choose_cutoff(MakoTimestamp::ZERO, Some(cutoff), None, self.oldest_native_read(),)', 'let mut pins = crate::mutex(&self.0); check()?;'],
    'crates/sto-rocksdb/src/row.rs': ['crate::history_core::at_or_before(', 'crate::history_core::valid_suffix(', 'suffix == &bytes[..16]', 'crate::history_core::retired_delete(', '0 if payload.is_empty() => None', 'bytes.extend_from_slice(&self.generation.to_be_bytes())'],
    'crates/sto-rocksdb/src/layout.rs': ['if actual > crate::history::native_low(self.cutoff())', 'self.reconcile_family(family(&names, id)?, cutoff, true)?',
        '.read_at(', '.scan_at::<Error>(', 'Version::from_entry_at(bytes, at, suffix, allowed)', 'self.decode_entry(bytes, at, suffix)?', 'if suffix == [0; 16] { self.published_cutoff() } else { self.cutoff }', 'self.anchor(table, key)', 'self.reconcile(cutoff, true)', 'self.native.publish_history(cutoff.to_be_bytes())?', 'self.native.advance_history(name, low)?', 'self.reconcile_family(family(&names, id)?, cutoff, true)?', 'self.native.write_versioned(&puts, META, ops)',
        'MakoTimestamp::from_be_bytes(self.native.covered_history(cutoff.to_be_bytes())?)',
        'let cutoff = self.covered_cutoff(self.cutoff())?', 'self.reconcile_family(name, self.covered_cutoff(self.cutoff())?, true)?',
        'history.1 != 0 && native.get_cf(META, crate::distributed::IMPORTING)?.is_some()'],
    'crates/mako-rocksdb-store/src/versioned.rs': ['rows.set_comparator_with_ts(', 'batch.put_cf_with_ts(', 'options.set_timestamp(time)', 'bt.cmp(at)',
        'let _manual = self.before_compaction()?', 'options.set_allow_write_stall(true); options.set_bottommost_level_compaction(',
        'if self.local.is_some() { return self.flush(); } let mut options = FlushOptions::default(); options.set_allow_write_stall(true); options.set_wait(true)',
        'plain.set_write_buffer_size(local::Rows::FAMILY_BYTES)', 'rows.set_write_buffer_size(local::Rows::FAMILY_BYTES)',
        'options.set_write_buffer_size(local::Rows::FAMILY_BYTES)',
        'rocksdb::properties::NUM_ENTRIES_ACTIVE_MEM_TABLE, rocksdb::properties::NUM_IMMUTABLE_MEM_TABLE,',
        'if store.db.property_int_value_cf(&cf, property).ok()? != Some(0) { return None; }',
        'if store.db.latest_sequence_number() != self.lease.borrow_dependent().sequence_number() { return None; }',
        'files.retain(|file| file.column_family_name != metadata)',
        'let left = self.row_tables(metadata)?; let right = other.row_tables(metadata)?;',
        'let same = left.len() == right.len() && left.iter().zip(right).all(',
        'if !same { return None; }',
        'if a.column_family_name != b.column_family_name || a.name != b.name || a.level != b.level || a.size != b.size { return false; }',
        'x.is_file() && y.is_file() && x.nlink() > 1 && y.nlink() > 1 && x.len() == a.size as u64 && y.len() == x.len() && x.dev() == y.dev() && x.ino() == y.ino()',
        'options.set_wal_recovery_mode(DBRecoveryMode::TolerateCorruptedTailRecords)',
        'if inspected.path != path || !inspected.has_family(metadata)', 'if existing && inspect',
        'layout, false, DBRecoveryMode::TolerateCorruptedTailRecords,', 'layout, create, DBRecoveryMode::AbsoluteConsistency,',
        'key.ends_with(&[0; WIDTH]) && T::is_delete(value)', '.increase_full_history_ts_low(', 'options.set_iter_start_ts([0; WIDTH])'],
    'crates/sto-rocksdb/src/distributed.rs': ['history_core::install(', 'batch.push((crate::history::CUTOFF_RECEIPT.to_vec(), Some(receipt)))', 'Install::Repeat => continue', 'Install::Stale => return Err(Error::StaleCommitTime)', 'shadow.insert(', 'history_core::next_generation(old_version)', 'rocks.write_rows(&writes, &ops)',
        'key.strip_prefix(&[0xff])', 'batch.push((physical, value))',
        'self.finish_creation(None)', 'rocks.native.has_rows(crate::layout::META)?', 'fn begin_import(', 'fn finish_import(',
        'required_u64(rocks.get(GENERATION)?, "data generation")? != 1', 'has_rows(&self.rocks())',
        'self.pending_import()?.is_some()', 'self.ensure_import_complete()?; self.apply_external(Source::History(',
        'rocks.native.flush_local(false)?; rocks.refresh_history()',
        'rocks.publish_history(', 'let rocks = self.rocks(); let mut cutoff = rocks.cutoff(); if !self.distributed { cutoff = self.native_refresh_limit(cutoff); } rocks.refresh_changed(cutoff)', 'mark.extend_from_slice(&position.index.to_be_bytes())', 'crate::history::above_cutoff(cutoff, proposed)'],
    'crates/sto-rocksdb/src/directory/creation.rs': ['Sha256::digest(body).as_slice() != sum', 'record.id != self.database_id()?',
        'self.ensure_import_complete()?',
        'let pending = pending(root)?', 'metadata(&root.join("CREATED"))?.map(|m| m.is_file())',
        'let marked = match choose_record(pending, created)', 'RecordName::Adopting => true',
        'RecordName::Created => false', 'Self::read(root, marked)?',
        'record.journal.is_some() && record.journal != journal', 'write(&pending, &record.encode(layout))?',
        'fs::rename(pending, self.root.join("CREATED"))?', 'super::sync(&self.root)?'],
    'crates/sto-rocksdb/src/database.rs': ['history_core::at_or_before(', 'history_core::next_generation(old)', 'rocks.write_rows(&writes, &ops)',
        'crate::directory::open(', 'if sync_writes { Durability::Sync } else { Durability::Wal }',
        'bytes.extend_from_slice(mako_rocksdb_store::versioned::COMPARATOR_NAME.as_bytes())',
        'rocks.activate_history(rocks.history_mark())?'],
    'crates/sto-rocksdb/src/transaction.rs': ['retained.lock_writes()', 'self.core.certify()', 'self.seal(time, MAX_COMMAND_BYTES)', 'crate::history_core::can_vote(', 'meta.held.load(', 'item.local.time.timestamp()', 'self.vote = Some(time)', 'self.db.apply_reserved(&rows)',
        'crate::history::above_cutoff('],
    'crates/mako-storage-rocksdb/src/lane.rs': ['self.bind(commit_time)?', 'prepared.admit_distributed(time)', 'id.is_some() && u64::from(table) != m.table', 'redo::sort(&mut logical)', 'shared.votes.register(id, commit_time, logical)', 'self.vote.take()', 'prepared.install_distributed(commit_time)'],
    'crates/mako-storage-api/src/votes.rs': ['.entry(id)', 'expected.as_deref() != Some(rows)', 'remove(&self.id)'],
    'crates/mako-storage-rocksdb/src/lib.rs': ['self.0.votes.check(id, rows)'],
    'crates/sto-rocksdb/src/directory.rs': ['check_adoption(root, group, true, tables.is_some(), tables, placement)?', 'check_private_generation(&root.join("generation-0"),', 'check_private_generation(&generation,', 'check_format_version(&format)?', 'crate::recovery::database_id(&db)?', 'format != format_bytes(group, durable)', 'adoption_identity(group, durable, distributed, tables, placement)?', 'Creation::check_layout(&root, &layout)?', 'File::open(path)?.sync_all()?',
        'if pending(root)? { Ok(RocksBlobs::inspect_rows(path, META, layout)?) } else { Ok(RocksBlobs::inspect_working_rows(path, META, layout)?) }',
        'Placement::Local if resuming => { Store::open_existing_strict(', 'Placement::Local => Store::from_native(Arc::new(RocksBlobs::reopen_working_rows::<crate::row::Collapsed>(',
        'file.sync_all()', 'fs::rename(', 'publish_link(',
        'if !crate::creation_core::private_history(logged, db.history_mark().1) '
        '|| db.get(crate::distributed::IMPORTING)?.is_some() || db.get(crate::history::CUTOFF_RECEIPT)?.is_some()',
        'write(&pending, &identity)?', 'native.ensure_metadata(META, block_layout)?', 'key: crate::recovery::DATABASE_ID', 'write(&root.join("CURRENT"), name.as_bytes())?'],
    'crates/raft-host/src/durable.rs': ['NewGroup::reserve(cfg, database.as_deref(), allocated.take())', 'Self::pending(cfg, database, None)?', 'Self::allocate()?', 'fs::rename(&temp, &path).map_err(allocation_io)?', 'fs::remove_file(&path)?', 'sync_parent(&path)?',
        'let founder = cfg.peers.len() == 1 && cfg.peers[0].id == cfg.node',
        'if !crate::bootstrap_core::allocation_owner(id, selected.map(|h| h.group), founder)',
        'id == 0 || Self::record(id, &setting, cfg, database)? != bytes',
        'checked.replay(self.log.journal.view(), &self.history, machine)',
        'if header.format != AUTHORITY_FORMAT', 'format: AUTHORITY_FORMAT.into()',
        'let fs: Arc<dyn StoreFs> = Arc::new(RealFs::with_sync_writes(true))',
        'raft_store::images::write(&*self.fs, &self.path.join("images"),',
        'self.log.journal.persist(raw)?', 'Membership::bootstrap(cfg.peers.clone())?', 'NewGroup::allocate()', 'random.read_exact(&mut bytes).map_err(allocation_io)?', 'membership.readdress('],
    'crates/raft-host/src/local.rs': ['plan.check_start(&cfg, placement, true)?', 'Opened::start(&cfg, placement, binding)?',
        'opened.checked.replay(view, &opened.checked.history, &*machine)?',
        'disk.journal.persist_checkpoint(', 'ProposalStatus::Applied', 'self.0.machine.apply_ordered(position, entry)', 'raft_core::retention::may_trim(',
        'Some(Step::CreateJournal | Step::AppendFirst)', 'entries: vec![(1, encode_command(None))]', 'machine.complete_bootstrap(crate::journal_identity(&cfg.directory)?)?', 'opened.readdress(&cfg, &*machine)?', 'opened.log.journal.flush()',
        'saved.ordered()', '.apply_ordered(position, entry)',
        'raft_core::retention::publish_cut(', '.checkpoint_barrier()'],
    'crates/raft-host/src/snapshot.rs': ['sync_generation(&directory)?', 'sync_dir(checkpoints.parent().ok_or("missing journal directory")?)',
        'let manifest = image.inspect().ok()?;', '.filter(|entry| entry.name.ends_with(".sst"))',
        'let old = File::open(self.directory.join(name)).ok()?; let before = old.metadata().ok()?; let after = regular_file(path).ok()?;',
        'before.is_file() && before.nlink() > 1 && before.len() == length && after.len() == length && before.dev() == after.dev() && before.ino() == after.ino()',
        'match previous.and_then(|old| old.linked_table(&name, &path)) { Some(expected) => expected, None => hash_file(&path).map_err(err)?, }'],
    'crates/raft-host/src/transport.rs': ['let manifest = image.validate().map_err(|e| e.to_string())?;'],
    'crates/raft-host/src/wire.rs': [
        'entry.fingerprint(at, previous)', 'cache.at == position && cache.previous == previous'],
    'crates/raft-host/src/cache.rs': [
        'self.ready.capacity() * size_of::<Slot>()', 'self.ready.len() + self.pinned',
        'crate::retention::cache_fits(count, room, limits.entries, outstanding)',
        'parking_lot::MutexGuard::unlocked(ring, || wal.sync())?', 'self.pool.changed.wait(&mut ring)',
        'ring.pinned += 1', 'ring.payload += bytes', 'ring.failed += 1'],
    'crates/raft-host/src/history.rs': [
        'view.enrolled(policy_key(group, self.base))?', 'previous: marker(self.base)', 'selected: marker(cut)',
        'for row in view.entries(self.base, index)?', 'digest = entry.fingerprint(at, digest)',
        'restored.seal(self.last())? != self.seal(self.last())?', 'direct.frozen = Some((cut, direct.head))',
        'crate::retention::checkpoint_due(', 'crate::retention::admit(', 'crate::retention::drain_count(',
        'self.suffix.drain(..count as usize)'],
    'crates/mako-runtime/src/gateway_client.rs': ['crate::gateway_protocol::GatewayClient'],
}


# The native adapters provide the evidence for may_trim. Check the order
# inside each adapter in addition to the regular call-site inventory.
CHECKPOINT_STEPS = [
    # Evidence and publication order used in the bootstrap prefix proof.
    ('crates/mako-runtime/src/log_ownership.rs', (
        'let pending = directory.pending().map_err(data_error)?',
        'let selected = directory.selected().map_err(data_error)?',
        'let existing = root.try_exists().map_err(storage)?; let record = directory.creation().map_err(data_error)?',
        'let source = bootstrap_core::data_source(selected, pending, record.is_some(), create, existing)',
        'if source == Source::Refuse', 'if source == Source::Prepare',
        'JournalInspection::require_no_allocation(root)', 'return Ok(Open::Fresh(directory, record))',
        'if id != record.id', 'let saved = view.identity().map_err(data_error)?',
        'let journal = match bootstrap_core::journal_source(existing, pending, head.position.index, saved.as_deref(), identity,)',
        'Some(Source::Inspect) => {', 'head.verify(&journal, owner, sync, identity, Some(&data),',
        'Some(Source::Prepare) => {', 'bootstrap.require_new_journal(&id, head.position.index)',
        'Ok(Open::Selected(data, journal))')),
    ('crates/sto-rocksdb/src/directory.rs', (
        'file.write_all(bytes)?', 'file.sync_all()?', 'fs::rename(&temporary, path)?', 'sync(path.parent().unwrap())')),
    ('crates/sto-rocksdb/src/directory.rs', (
        'write(&pending, &identity)?', 'native.ensure_metadata(META, block_layout)?',
        'key: crate::recovery::DATABASE_ID', 'rocks.write_batch(&ops)?',
        'publish(&root, &public, &name)?')),
    ('crates/raft-host/src/durable.rs', (
        'let mut file = fs::File::create_new(&temp).map_err(allocation_io)?',
        'file.sync_all().map_err(allocation_io)?', 'fs::rename(&temp, &path).map_err(allocation_io)?',
        'for parent in std::path::absolute(&cfg.directory)')),
    ('src/deptran/raft/store/src/journal.rs', (
        'let (identity, mut authority) = resolve(None).map_err(io::Error::other)?',
        'let side = staging::claim(parent, &name, database.as_deref()).map_err(creating)?',
        'staging::pin_base(&side).map_err(creating)?', 'let mut journal = Journal::create_bound(',
        'journal.flush().map_err(io::Error::other)?', 'fresh.publish(&side).map_err(creating)?',
        'fs::File::open(&side).and_then(|f| f.sync_all()).map_err(creating)?',
        'staging::publish(&side, path).map_err(creating)?', 'for ancestor in path.ancestors()',
        'fs::File::open(p).and_then(|f| f.sync_all())?')),
    ('src/deptran/raft/store/src/journal/staging.rs', (
        'fs::remove_file(side.join(OWNER))?', 'fs::remove_file(side.join(BASE))?',
        'File::open(side)?.sync_all()?', 'fs::rename(side, path)')),
    ('crates/raft-host/src/durable.rs', (
        'let opened = Self::open(cfg, placement, binding)?',
        'if opened.log.journal.sequence == 0 && opened.checked.header.founder.is_some()',
        'fs::remove_file(&path)?', 'sync_parent(&path)?')),
    ('crates/mako-runtime/src/node.rs', (
        'pub fn start_embedded(config: Config)',
        'if embedded && sync && config.nodes == 1 && !config.migration && config.manager.is_none() && matches!(mode, crate::log::Mode::Local(_))',
        'Open::Fresh(directory, _) => directory.enable_local_journal()',
        'Open::Selected(data, plan) if plan.as_ref().is_none_or(|p| p.direct())',
        'data.enable_local_journal()', 'log.recover_local(store, &node.network)?')),
    ('crates/mako-runtime/src/node/group.rs', (
        'Self::start_inner(members, journal, false)', 'Self::start_inner(members, journal, true)',
        'if embedded && matches!(mode, Mode::Local(_)) && matches!(journal, JournalPlacement::Local)',
        '&& checked.as_ref().is_none_or(|p| p.direct()) && sorted.values().all(|m| matches!(m.placement, StoragePlacement::Local))',
        'directory.enable_local_journal()', 'data.enable_local_journal()')),
    ('crates/raft-host/src/local.rs', (
        'opened.log.journal.stream()', 'let mut deferred = false',
        'if let Some(barrier) = direct.as_mut().and_then(|o| o.log.journal.local_wal())',
        'if machine.bind_local_journal(Arc::new(move || live.sync_live()))?',
        'wal = Some(barrier); deferred = true')),
    ('crates/mako-rocksdb-store/src/local.rs', (
        'pub fn bind_local_journal(', 'self.flush_families()?; state.barrier = Some(barrier)',
        'pub fn flush_local(', 'state.drain(self)?; if retire { state.barrier = None; }')),
    ('src/deptran/raft/store/src/journal.rs', (
        'pub fn append_direct(', 'let defer = defer && hard.term == self.state.hard.term',
        '&& hard.vote == self.state.hard.vote && self.state.hard.commit == self.view().last()',
        'self.save(&mut record, CheckpointMarkers::default(), defer)',
        'if defer { self.base.append_unforced(&ops) } else { self.base.persist(&ops) }')),
    ('src/deptran/raft/store/src/rocks.rs', (
        'if self.unforced_tail && self.db.property_int_value(rocksdb::properties::CUR_SIZE_ACTIVE_MEM_TABLE)',
        'self.db.flush_wal(true).map_err(io::Error::other)?; self.unforced_tail = false; let mut options',
        'options.set_allow_write_stall(true); options.set_wait(false); self.db.flush_opt(&options).map_err(io::Error::other)?',
        'fn append_unforced(', 'self.check_rotation()?; if self.rotation.is_some() { return self.write(ops); }',
        'self.db.write(Self::batch(ops)).map_err(io::Error::other)?; self.unforced_tail = true')),
    ('crates/mako-rocksdb-store/src/local.rs', (
        'if self.dirty {', 'let sync = self.barrier.as_ref()', 'sync()?', 'rows.flush_families()?',
        'self.covered = self.history', 'self.dirty = false')),
    ('crates/mako-rocksdb-store/src/local.rs', (
        'fn before_flush(&self)', 'state.drain(self)?; Ok(Some(state))',
        'fn flushed(&self)', 'let guard = self.before_flush()?',
        'if guard.as_ref().is_none_or(|state| state.barrier.is_none()) { self.flush_families()?; }',
        'Ok(guard)')),
    ('crates/mako-rocksdb-store/src/local.rs', (
        'fn before_compaction(', 'let _journal = self.before_flush()?',
        'local.manual.fetch_add(1, Ordering::Relaxed)', 'Manual(local)')),
    ('crates/mako-rocksdb-store/src/local.rs', (
        'pub fn publish_history(', 'state.history = cutoff', 'if !state.dirty { state.covered = cutoff; }',
        'else { self.sync_wal()?; }')),
    ('crates/sto-rocksdb/src/layout.rs', (
        'self.native.publish_history(cutoff.to_be_bytes())?', '*self.history.write().unwrap() = mark',
        'let cutoff = self.covered_cutoff(cutoff)?', 'self.reconcile_family(family(&names, id)?, cutoff, true)?',
        'let covered = cutoff.to_be_bytes()', 'crate::mutex(&self.pending).retain(|_, last| *last > covered)')),
    ('crates/sto-rocksdb/src/distributed.rs', (
        'rocks.native.flush_history(crate::layout::META)?',
        'if rocks.native.supports_local_journal() { rocks.refresh_changed(rocks.cutoff())')),
    ('crates/mako-runtime/src/log.rs', (
        'let bound = self.persistent.bind_local_journal(sync)', 'self.gate.lock().journal_bound = bound',
        'self.persistent.flush_local(retire)', 'if retire { self.gate.lock().journal_bound = false; }')),
    ('crates/mako-runtime/src/log.rs', (
        'self.persistent.compact_receipts(crate::application::Position::from(p).into())',
        'index.base = p.index', 'let journal_bound = gate.journal_bound',
        'drop(index); drop(gate); drop(obsolete)',
        'if journal_bound && !self.persistent.history_mark().0.is_zero() { self.persistent.refresh_history()')),
    ('crates/mako-rocksdb-store/src/lib.rs', (
        'pub fn checkpoint(&self, destination: &Path)', 'let _journal = self.flushed()?',
        'checkpoint.create_checkpoint_with_log_size(destination, u64::MAX)')),
    ('crates/mako-rocksdb-store/src/local.rs', (
        'if state.barrier.is_none()', 'return rows.db.write_opt(batch, &rows.write)',
        'if self.buffers.get_usage() >= Self::DRAIN', 'state.drain(rows)?',
        'if self.manual.load(Ordering::Acquire) != 0', 'let force = state.barrier.as_ref()', 'force()?',
        'state.dirty = true', 'rows.db.write_without_wal(batch)')),
    ('crates/mako-runtime/src/log.rs', (
        'Self::Local(host) if local_transaction => host.propose_transaction(term, bytes)',
        'Self::Local(host) => host.propose(term, bytes)', 'Self::Raft(host) => host.propose(term, bytes)',
        'let local_transaction = sto_core::protocol::verified::recovery::local_transaction(',
        'Operation::Record(record) => record.transaction().members.len(), Operation::Session(_) => 0',
        'binding.host.propose(authority, command, local_transaction)')),
    ('crates/mako-runtime/src/prepared.rs', (
        'pub(crate) fn retry_restored(', 'engine.id == Some(id) && matches!(engine.phase, Phase::Preparing | Phase::Prepared) && !resolve_prepared(lane)',
        'fn resolve_prepared(', 'if let Ok(Some(outcome)) = decision(&store, &engine.network, &transaction, true)',
        'if engine.complete(&transaction, outcome).is_ok()', 'lane.finish_external(outcome)')),
    ('crates/mako-runtime/src/receiver.rs', (
        'let result = lane.engine_mut().restore(id)', 'if matches!(result, Ok(true)) { lane.seal_external()',
        '!store.migration && store.log.sessions().is_none() && store.local.get().and_then(|log| log.local_host()).is_some_and(|host| host.raft().is_none())',
        'restored = Some((id, std::time::Instant::now()))')),
    ('crates/mako-runtime/src/prepared.rs', (
        'pub(crate) fn recover_local(', 'participant.restore(transaction.id)?',
        'let outcome = local_decision(store, transaction, true)?', 'participant.complete(transaction, outcome)?')),
    ('crates/mako-runtime/src/log.rs', (
        'self.local_host().filter(|h| h.unforced_writes())', 'for transaction in &unfinished',
        'if host.status().log.due() { host.checkpoint().map_err(ownership::host_error)?; }',
        'crate::prepared::recover_local(store, network.clone(), transaction)?',
        'if !unfinished.is_empty() { host.sync_wal().map_err(ownership::host_error)?; }')),
    ('crates/raft-host/src/local.rs', (
        'self.propose_direct(expected_term, bytes, false)',
        'if let Some(host) = self.raft() { return host.propose(expected_term, bytes); }',
        'self.append(expected_term, encode_command(Some(&bytes)), transaction)',
        'let proposal = self.append(self.status().term, command, false)')),
    ('crates/raft-host/src/local.rs', (
        'fn finish_local(&self)', 'self.cache.force()?; self.machine.flush_local(true)?')),
    ('crates/raft-host/src/cache.rs', (
        'let wanted = self.owner.applied.load(Ordering::Acquire)', 'let _forcing = self.forcing.lock()',
        'if self.owner.synced.load(Ordering::Acquire) < wanted', 'wal.sync_live()?',
        'self.owner.synced.fetch_max(applied, Ordering::Release)')),
    ('crates/mako-rocksdb/src/runtime.rs', (
        'client::resolve_transaction(network, store.clone(), id, TIMEOUT)',
        'if previously_pending && outcome == Outcome::Commit { store.log.sync_wal()?; }',
        'if result.is_ok() { self.0.session.acknowledge(id); }')),
    ('crates/mako-rocksdb/src/runtime.rs', (
        'let result = self.call(command).and_then(', 'if sync { self.shared.node.store.log.sync_wal()',
        'self.shared.session.acknowledge(self.id)')),

    ('crates/mako-runtime/src/storage.rs', (
        'pub(crate) fn historical(&mut self)', 'self.permit.historical()',
        'if self.snapshot.is_none()', 'self.pin.take()')),
    ('crates/mako-runtime/src/log.rs', (
        'writer_epochs: store.migration.then(Arc::default)',
        'gate.handoff_readers += 1', 'self.release_active(&mut gate); self.writer.take()',
        'self.historical = true', 'writer: self.state.writer_epochs.as_ref().map(|epochs| epochs.enter())')),
    ('crates/mako-runtime/src/log_history.rs', (
        'self.writer_epochs.as_ref().unwrap_or(&store.epochs)',
        'let writers = state.writer_epochs(store)', 'if !writers.drained(cut)?',
        'let term = self.history_barrier()?', 'self.propose_history(term, None)')),
    ('crates/mako-runtime/src/log/materialization.rs', (
        'if let Some(row) = record.rows.first()',
        'gate.materialization.row_clock = gate.materialization.row_clock.max(row.commit_time.timestamp())',
        'gate.materialization.records.push(record)')),
    ('crates/mako-runtime/src/log_history.rs', (
        'let pending = gate.materialization.row_clock', 'drop(index); drop(gate)',
        'state.persistent.history_clock().map_err(engine)?.max(pending)',
        'report.held_by = wire::HistoryLimit::CaughtUp')),
    ('crates/mako-runtime/src/log.rs', (
        'let _owner = store.journal_owner.try_write_until(deadline)',
        'let _coordinators = store.coordinators.try_write_until(deadline)',
        'gate.handoff_readers == 0', 'binding.state.history.handoff(term, joined)')),
    ('crates/mako-runtime/src/node.rs', (
        'let _owner = self.store.journal_owner.try_read()',
        'let admission = self.store.coordinators.try_read_until(deadline)', 'drop(admission)',
        'let remaining = deadline.saturating_duration_since(std::time::Instant::now())',
        'host.read_barrier(observed.term, remaining)', 'current.term != observed.term')),
    ('crates/mako-rocksdb/src/snapshot.rs', (
        'let results: Vec<_> = values.collect()', 'let failed = expired.or_else(|| self.token.check().err())',
        'Ok(backend::PinnedSnapshot::Native(pin)) if pin.is_sharded()',
        'results.iter().find_map(|row| row.as_ref().err().cloned())',
        'results.into_iter().map(|_| Err(error.clone())).collect()')),
    ('crates/mako-rocksdb/src/snapshot.rs', (
        'let lease = token.registration()?', 'let mut session = self.backend.begin_snapshot(lease)?',
        'session.bind_snapshot(lease)', 'body(&mut *session)', 'let cleanup = session.rollback()',
        'self.remember(&cleanup); cleanup?', 'lease.check_registration()?; result')),
    ('crates/mako-rocksdb/src/lib.rs', (
        'let rows = self.snapshot_read(&token, |session| {', 'iter.snapshot = Some(token)',
        'if let Err(e) = token.check()', 'let item = self.rows.next()')),
    ('crates/mako-rocksdb/src/snapshot.rs', (
        'self.token.check().map(drop)', 'self.status().ok()?', 'self.position.map(|i| (self.rows[i].0.as_ref()')),
    ('src/cluster/runtime.rs', (
        'local.participant = ParticipantState::recover(self.owner,',
        'if !recovery.transactions_restored()? || recovery.authority()? != authority',
        'local.snapshot = runtime().snapshot()?;',
        'self.publish_admission(&local)?; self.metadata_fenced.store(false,Ordering::Release)',
        'self.authority.store(authority,Ordering::Release)',
        'self.data_ready.store(Status::Ok as u32,Ordering::Release); drop(local)')),
    ('crates/mako-runtime/src/history.rs', (
        'fn check_pins(&self, confirm_leadership: bool)', 'let limit = peers.check()?', 'if confirm_leadership {',
        'let permit = self.log()?.admit()?', 'permit.check()?',
        'if book.active_term(self.id, self.timestamp)? != permit.authority()',
        'self.check_local()?; self.check_remote_age(peers, limit)?')),
    ('crates/mako-runtime/src/log.rs', (
        'fn admit(&self) -> Result<Box<dyn CommitPermit>>',
        'let _enter = self.admission.read(); let (binding, term) = self.authority()?',
        'binding.permit(term, None)', 'fn authority(&self) -> Result<(&Binding, u64)>',
        'self.authority_until(None)', 'fn authority_until(&self, deadline: Option<Instant>)',
        'let timeout = deadline.map_or(self.timeout,', 'self.timeout.min(end.saturating_duration_since(Instant::now()))',
        '.read_barrier(status.term, timeout)', 'binding.leads(&*binding.gate_until(deadline)?, status.term)?')),
    ('crates/mako-runtime/src/client.rs', (
        'fn check_read_snapshot(&self)', '.map_or(Ok(()), |pin| pin.check())',
        'fn attempt<T>(&mut self, operation:', 'let result = operation(this)?',
        'this.check_read_snapshot()?; Ok(result)')),
    ('crates/mako-runtime/src/history.rs', (
        'if let Some(version) = self.routing_version', '.and_then(|node| node.admission_view())',
        'sto_core::protocol::verified::admission::historical_route(')),
    ('crates/mako-runtime/src/client.rs', (
        'if !timestamp.is_valid() || timestamp.origin() != 1',
        'self.proposal = self.proposal.max(timestamp)', 'fn register(&mut self)',
        'let transaction = self.descriptor()?', 'self.store.journal.apply(&Record::Begin(')),
    ('crates/mako-runtime/src/prepared.rs', (
        'if begin {', 'store.protect_participant(request.stream.node)?',
        'self.worker.begin_participant(request.identity.term)')),
    ('crates/mako-runtime/src/storage.rs', (
        'fn protect_participant(', '(origin != self.owner).then(|| self.coordinators.read())',
        'self.protect()')),
    ('crates/mako-runtime/src/log_history.rs', (
        'fn close_sharded_history(', 'let pending = gate.pending.values()', '.filter_map(|p| p.vote)',
        'sto_rocksdb::history::can_close(', 'gate.closed = gate.closed.max(at)',
        'sto_core::clock::distributed::global_distributed().observe(at)')),
    ('crates/mako-runtime/src/log.rs', (
        'if let Some((id, time)) = vote', 'sto_rocksdb::history::above_cutoff(gate.closed, time)',
        'gate.pending.insert((self.incarnation, sequence), PendingCommand',
        'binding.host.propose(authority, command, local_transaction)')),
    ('crates/mako-runtime/src/history/shard.rs', (
        'protection.close_history(at)?', 'let id = self.history.0.lock().register(Pin',
        'protection.check()?', 'book.verify_remote(at, pin)?; if book.active_term(')),
    ('crates/mako-runtime/src/client.rs', (
        'let (limit, single_page) = limit; self.attempt(|this| {',
        'snapshot.preflight_scan(&mut this.remotes, &segments)?', 'for segment in segments',
        'snapshot.touch(&mut self.remotes, target.owner)?', 'Some(snapshot) => Action::SnapshotScanPage',
        'driver.consume(&bytes, rows, limit)?')),
    ('crates/mako-runtime/src/client.rs', (
        'snapshot.touch(&mut this.remotes, target.owner)?', 'Some(snapshot) => Action::SnapshotGet')),
    ('crates/mako-runtime/src/prepared.rs', (
        'store.history.check_route(access, *timestamp)?', 'store.log.snapshot_get(table.log_id, key, *timestamp)?')),
    ('crates/mako-runtime/src/scan.rs', (
        'protection.range(access, &range_lower, &range_upper)?', 'store.history.check_route(access, timestamp)?',
        '.snapshot_scan(table.log_id, lower.clone(), upper.clone(), reverse, 1, *at)?')),
    ('crates/mako-runtime/src/migration.rs', (
        'global_distributed().observe(timestamp)', 'sink(sink_context, status, Bytes::from_slice(&payload))')),
    ('crates/mako-runtime/src/migration_metadata.rs', (
        'let time = commit_participant(', 'store.history.copied(generation, time.timestamp())')),
    ('crates/mako-runtime/src/log_history.rs', (
        'self.wait_for_install(gate, false)?', 'self.flush_locked(gate, index.position.into())?',
        'self.persistent.apply_history(', 'index.publish(change)', 'self.history.apply(retained)')),
    ('crates/mako-runtime/src/log.rs', (
        'let publication = sto_rocksdb::history::publication(', 'if publication == Publication::Reuse',
        'if image.position.index > self.position()?.index', 'self.wait_for_install(&mut gate, true)?',
        'self.persistent.publish_checkpoint(', 'if publication == Publication::Rebuild',
        'self.replay.reset_accelerator()?', 'self.load_persistent()?')),
    ('crates/mako-runtime/src/log.rs', (
        'fn snapshot_get(', 'MakoTimestamp,) -> Result<Option<Vec<u8>>> { self.flush()?;', '.persistent.snapshot_get(table, key, at)',
        'fn snapshot_scan(', 'MakoTimestamp,) -> Result<Vec<wire::Row>> { self.flush()?;', '.persistent.snapshot_scan(table, lower.as_ref()')),
    # A new image must survive loss of the process as soon as the base
    # names it. Include the directories created only on the first transfer.
    ('src/deptran/raft/store/src/journal.rs', (
        'fs::create_dir(side.join(', 'RocksBase::placed_journal(&side.join(',
        'staging::pin_base(&side)', 'journal.flush().map_err(io::Error::other)?',
        'fs::File::open(&side).and_then(|f| f.sync_all())', 'staging::publish(&side, path)',
        'for ancestor in path.ancestors()', 'fs::File::open(p).and_then(|f| f.sync_all())?')),
    ('src/deptran/raft/store/src/images.rs', (
        'f.sync_data()?', 'fs.rename(&tmp, &dir.join(&name))?', 'fs.sync_dir(dir)?; crash_point(', 'Ok(name)')),
    ('crates/raft-host/src/snapshot.rs', (
        'sync_tree(directory)?', 'sync_dir(checkpoints)?', 'sync_dir(checkpoints.parent().ok_or(')),
    # Only the leased journal's name can supply the replay plan's image.
    ('crates/raft-host/src/snapshot.rs', (
        'let bytes = raft_store::images::read_checked(fs, &root.join(',
        'name)?; let reference: Reference = crate::wire::decode(&bytes).map_err(invalid)?',
        'if reference.group != group || reference.position != position',
        'safe_name(&reference.generation).map_err(invalid)?',
        'let manifest = image.inspect()?')),
    ('crates/raft-host/src/inspection.rs', (
        'let image = if let Some(name) = &state.image',
        'let position = Position { index: state.snap_index, term: state.snap_term, }',
        'let (image, manifest) = snapshot::Image::from_journal(',
        '&cfg.directory, header.group, position, name,)?', 'membership = image.read_membership(&manifest)?',
        'else if state.snap_index != 0', 'let recovery = membership_core::recover_origin(')),
    ('crates/raft-host/src/inspection.rs', (
        'if !membership_core::may_replay(self.recovery, applied.index, state.hard.commit)',
        'if applied.index >= state.snap_index && term_at(view, applied.index)? != Some(applied.term)',
        'let mut applied = self.check_position(view, machine)?;',
        'let plan = crate::retention::checkpoint_replay((state.snap_index, state.snap_term), '
        'state.image.is_some(), self.image.as_ref().map(|image| { let p = image.reference.position; '
        '(p.index, p.term) }), applied.index, state.hard.commit,).ok_or_else(',
        'if plan.restore {', 'image.verify_recovery()?', 'machine.recovery_origin(&image.directory,',
        'machine.restore_checkpoint(&image.directory, expected)?',
        'applied = machine.recovery_position()?; if applied != expected',
        'machine.checkpoint_committed(&image.directory, expected)',
        'for row in view.entries(plan.after, plan.through)?', 'machine.apply_ordered(position, entry)?',
        'if machine.recovery_position()? != position', 'machine.verify_recovered(applied)')),
    ('crates/raft-host/src/transport.rs', (
        'let manifest = image.validate()', 'let begin = call(', 'snapshot::stream_file(')),
    ('crates/raft-host/src/snapshot.rs', (
        'self.validate_received()?', 'if !authorize(&manifest, &members)',
        'sync_generation(&self.image.directory)?', 'machine.validate_origin(',
        'machine.validate_checkpoint(&self.image.directory, self.image.reference.position)?')),
    ('crates/raft-host/src/runtime.rs', (
        'let opened = open(&mut cfg)?', 'let recovered = recover(&mut cfg, &*machine, opened)?',
        'None => listen(&cfg)?')),
    ('crates/raft-host/src/runtime.rs', (
        'Opened::start(cfg, &placement, binding)?', 'if publish {',
        'machine.complete_bootstrap(crate::journal_identity(&cfg.directory)?)?',
        'opened.readdress(cfg, &*machine)?')),
    ('crates/raft-host/src/runtime.rs', (
        '.save_image(p, &crate::wire::encode(&image.reference)?)?',
        'Event::InstallSnapshot {', 'Some((name, image.manifest()?)),',
        '.send(Application::Publish(image, token))',
        'Message::Published(image, result, token) => { result?;', 'self.awaiting_image = false;',
        'token.send(Response::Snapshot { term: self.core.current_term_, accepted: true, })')),
    ('crates/mako-runtime/src/log.rs', (
        'if ownership::joining(&config) && backing.as_ref()', 'ownership::require_empty(&*working)?',
        'let binding = ownership::bind(')),
    ('crates/mako-runtime/src/log.rs', (
        'if ownership::joining(&config) && backing.as_ref()',
        'seed::require_empty(store)?', 'let open = ownership::inspect(', 'let binding = ownership::bind(')),
    ('crates/mako-runtime/src/log_ownership.rs', (
        'if may_create && joining(mode) && !controller.join(',
        'Directory::acquire(path, may_create)', 'if joining(mode) && path.join(')),
    ('crates/mako-runtime/src/node.rs', (
        'let open = inspect(', 'if plan.moves_singleton(cfg)', 'manager.check_replica_move(config.owner)?',
        'let (db, binding) = open.database(')),
    ('src/deptran/raft/store/src/base.rs', (
        'ops.push(Op::Put(KEY_SNAP.to_vec(), snapshot_bytes(s)))',
        'ops.push(Op::DeleteRange(entry_key(0), entry_key(s.index + 1)))')),
    ('src/deptran/raft/store/src/journal.rs', (
        'base::ops_for(record, sequence, &mut top, &mut ops)',
        'if let Some(previous) = markers.previous', 'let marker = descriptor_key(&previous)',
        'let mut marker_end = marker.clone()', 'marker_end.push(0)', 'ops.push(Op::DeleteRange(marker, marker_end))',
        'if let Some(key) = markers.selected { ops.push(Op::Put(descriptor_key(&key), vec![1]))',
        'checkpoint_order(&ops, cut)', 'self.base.persist(&ops)', 'self.streamed_last = Some(top)', 'self.state.apply(std::mem::take(record))?')),
    ('src/deptran/raft/store/src/journal.rs', (
        'self.barrier(true)?', 'self.read_selection(order)', 'self.base.get(base::KEY_SNAP)',
        'Ok(SelectedCheckpoint {')),
    ('crates/raft-host/src/local.rs', (
        'let reservation = self.0.cache.reserve(command.capacity())?', 'let defer = crate::retention::defer_sync(self.0.deferred, status.membership.unshared(self.0.config.node), transaction,)',
        'let (result, raw) = disk.journal.append_direct(Hard {', '}, command, defer)',
        'let saved = match opened.checked.history.append(position, &raw)', 'status.committed = position',
        'self.0.machine.apply_ordered(position, entry)', 'result.and_then(|()| { if self.0.machine.applied_position()? == position',
        'status.applied = position', 'reservation.applied(position, raw, digest)', 'proposal.set(ProposalStatus::Applied)')),
    ('src/deptran/raft/store/src/journal.rs', (
        'let through = last.checked_sub(suffix.len() as u64)', 'self.view().entries(self.state.snap_index, through)?',
        'entries.push((row.term, row.command().to_vec()))', 'entries.extend(suffix)', 'self.state.entries = entries',
        'self.streamed_last = None')),
    ('crates/raft-host/src/cache.rs', (
        'parking_lot::MutexGuard::unlocked(ring, || wal.sync())?', 'owner.synced.fetch_max(through, Ordering::Release)',
        'if !crate::retention::may_evict(slot.at.index, durable, applied)', 'let old = ring.ready.pop_front().unwrap()',
        'ring.payload -= old.raw.capacity()')),
    ('crates/raft-host/src/local.rs', (
        'if self.deferred { self.cache.force()?; }',
        'let frozen = crate::snapshot::freeze(', 'let policy = opened.checked.history.policy_change(self.config.group, cut.index)',
        'disk.journal.persist_checkpoint(Record { snapshot: Some(SnapRef',
        '}, policy).inspect_err(fence)?',
        'let selected = disk.journal.checkpoint_barrier().inspect_err(fence)?',
        'if !raft_core::retention::may_trim(cut.index, manifest.position.index, validated, '
        'selected.names(manifest.position.term, &name), selected.index(), '
        'selected.select_op(), selected.trim_op(),)',
        'opened.checked.history.compact(cut.index, seal, true)?', 'self.cache.trim(cut.index)',
        'opened.checked.image = Some(image.clone())',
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
    # Reconstruct the suffix and compare while both inputs are read-only.
    ('crates/mako-runtime/src/log_rebuild.rs', (
        'verify_source(&journal, &token, &identity)?', 'journal.recover_private(state)',
        'data.evidence.verify_same_contents(&copy.evidence)', 'let db = data.reopen(',
        'open_log(mode, journal_placement, journal.into_inspection())?',
        'log.enroll(token.descriptor()?)')),
    # A timer can propose new ordered entries. Complete creation and bind
    # every member before it starts. Keep the driver live until it stops.
    ('crates/raft-host/src/local.rs', (
        'machine.complete_bootstrap(crate::journal_identity(&cfg.directory)?)?',
        'let worker = Worker::start(inner.clone())?')),
    ('crates/mako-runtime/src/log/group.rs', (
        'let (host, group) = Driver::start(config, seed, machine.clone(), journal, binding)?',
        'app.log.binding.set(Binding {', 'let timer = session::Timer::start(',
        '*binding.expiry.lock() = Some(timer.clone())')),
    ('crates/mako-runtime/src/node.rs', (
        'log.start_backing(', 'node.server = Some(RunningShard::start_with_gateway(',
        'log.start_expiry(&node.store)?',
        'node.collector = Some(crate::log::history::Collector::start(&node.store, log, std::time::Duration::from_secs(3600),')),
    ('crates/mako-runtime/src/node.rs', (
        # Closing the log ends any quorum wait of a collector that was told to stop.
        'collector.request_stop()', 'self.server.take()', 'self.store.shutdown()', 'self.store.log.shutdown()',
        'self.collector.take()')),
    ('crates/mako-runtime/src/node/group.rs', (
        'collector.request_stop()', 'handle.store.shutdown()', 'handle.store.log.shutdown()', 'self.collector.take()')),
    ('crates/mako-runtime/src/manager.rs', (
        'self.worker.take()', 'self.log.shutdown()', 'self.observer.take()', 'self.manager.shutdown()')),
    ('crates/mako-runtime/src/log.rs', (
        'let expiry = binding.expiry.lock().take()', 'timer.request_stop()', 'binding.host.shutdown()', 'timer.join()',
        'binding.flusher.lock().take()')),
    ('crates/raft-host/src/runtime.rs', (
        'let shutdown = |mut group: Group, rx: mpsc::Receiver<Message>| {', 'drop(rx); group.peers.clear()',
        'group.snapshot_peers.clear()', 'drop(group.application)', 'for thread in group.peer_threads',
        'let _ = app_thread.join()', 'drop(group.retire)', 'let _ = cleanup.join(); poll.shutdown(); };')),
]
READ_STEPS = [
    # The facade alone can repeat its private point body. It must withhold
    # the value until admission, certification and cleanup have all succeeded.
    ('crates/mako-rocksdb/src/lib.rs', (
        'fn current_read<T>', 'let deadline = Instant::now() + TIMEOUT',
        'self.backend.begin_read(deadline)', 'let read = body(&mut *session)',
        'self.check_admission(&*session)?', 'session.commit()?; Ok(value)',
        'session.rollback()?; Err(error)', 'match result.map_err(Error::for_read)',
        'e.kind() == ErrorKind::TryAgain && delay < remaining')),
    ('crates/mako-rocksdb/src/lib.rs', (
        'self.read(None, key.as_ref(), options)', 'self.read(Some(cf), key.as_ref(), options)',
        'return self.snapshot_read(snapshot, |session| session.get(table, key))',
        'self.current_read(|session| { self.check_admission(session)?; session.get(table, key)',
        'let owned: Vec<_> = keys.into_iter().collect()', 'match self.current_read(|session| { keys.iter()',
        '.map(|key| { self.check_admission(session)?; session.get(table, key)',
        'Ok(values) => values.into_iter().map(Ok).collect()')),
    ('crates/mako-rocksdb/src/error.rs', (
        'fn for_read(mut self)', 'matches!(self.kind, ErrorKind::UnknownCommit | ErrorKind::Aborted)',
        'return Self::read_interrupted()', 'self.transaction = None')),
    ('crates/mako-rocksdb/src/runtime.rs', (
        'self.start_session(Mode::Transaction)', 'self.start_session(Mode::Read(deadline))',
        'let index = self.0.start_lane(&mode)?', 'match mode.wait(wait)',
        'None => match shared.claim_lane(&mode)', 'client = if plain { client.with_session(shared.session.clone())',
        'client.with_handoff(shared.session.clone())', 'let fenced = client.is_fenced()',
        'lanes.slots[index] = if plain {', 'if fenced { Lane::ReadFenced } else { Lane::Free }',
        'Mode::Transaction => client.begin(shared.node.store.clone(), worker)',
        'Mode::Read(end) => client.begin_read_until(shared.node.store.clone(), worker, *end)',
        'ready.send(Ok((tx.id(), tx.authority())))', 'let result = tx.commit()')),
    ('crates/mako-runtime/src/client.rs', (
        'fn begin_read_until', 'self.attempt != 0 || !matches!(self.allocation, session::Allocation::Local(_))',
        'self.begin_inner(store, worker, None, Some(Standalone::Point(deadline)))',
        'let plain = matches!(standalone, Some(Standalone::Point(_)))',
        'Standalone::Scan(end) | Standalone::Point(end) => end',
        'store.protect_coordinator_until(end.min(Instant::now() + timeout))?',
        'deadline: read_deadline, plain,', 'self.take_number(&store, &protection, read_deadline, plain)?',
        'handoff: matches!(self.allocation, session::Allocation::Handoff(_)), plain,',
        'if self.plain || !snapshot.belongs_to(&self.store)', 'if self.plain || self.read_snapshot.is_some()',
        'let first_write = !self.wrote')),
    ('crates/mako-runtime/src/client/session.rs', (
        'if state.ack != previous { self.0.room.notify_one()',
        'self.0.room.wait_until(state, until).timed_out()', 'self.0.turn.try_lock_until(until)',
        'let mut state = match read', 'if state.unbound > 0 && (state.last - state.ack)',
        'if read.is_none() { state.session = sessions.open(Kind::Client)?',
        'if read.is_some() { sessions.reserve_read((state.session.id != 0).then_some(id), state.ack, term)',
        'e.code == ErrorCode::SessionBusy && state.ack < state.last => { self.wait_for_room(&mut state, until)?',
        'Ok(None) => { state.unbound += 1; return Ok(None)', 'state.last = id.attempt',
        'self.pin.as_ref().map_or(Ok(()), Reservation::finish_read)',
        'self.sender.0.numbers.lock().unbound -= 1', 'self.sender.0.room.notify_one()',
        'drop(pin);', 'if self.plain || (known && (!self.handoff || !started))',
        'self.sender.acknowledge(id)', 'let pin = session.take(',
        'read_deadline.filter(|_| plain), until,')),
    ('crates/mako-runtime/src/log_session.rs', (
        'fn reserve_read(', 'if binding.host.leader_term() != Some(term)',
        'let index = binding.state.index.lock(); running.reserve_read(&index.sessions, &index.transactions, id, ack, term)')),
    ('crates/sto-core/src/protocol/sessions.rs', (
        'fn running(&self, session: u64)', '|| self.crosses_participant(session, u64::MAX)',
        'let running = self.running(session)', 'book.due(entries, session, time, running)',
        'policy::expire(time, read.last_ms, book.header.limits.idle_ms, true, running, false,)',
        'pub fn reserve_read(', 'if !leases.observe_term(term) { return Err(Error::new(ErrorCode::RouteChanged,',
        'book.active(id.session(), id.attempt)?.kind != Kind::Client',
        'if !leases.due(book, entries, id.incarnation, time)',
        'self.reserve(book, entries, id, ack, Kind::Client, term).map(Some)',
        'let limit = book.header.limits.max_sessions as usize', 'leases.due(book, entries, id, time)')),
    ('crates/mako-runtime/src/storage.rs', (
        'fn protect_coordinator_until(&self, deadline: Instant)', 'self.coordinators.try_read_until(deadline)',
        'self.protect_admitted(false, true, self.log.admit_until(deadline)?)')),
    ('crates/mako-runtime/src/log.rs', (
        'fn admit_until(&self, deadline: Instant)', 'self.admission.try_read_until(deadline)',
        'let (binding, term) = self.authority_until(Some(deadline))?', 'binding.permit(term, Some(deadline))',
        'let mut gate = self.gate_until(deadline)?', 'self.leads(&gate, term)?',
        'history::check_pending(&mut gate, term)?', 'gate.active = gate.active.checked_add(1)')),
    ('crates/sto-core/src/protocol/commit.rs', (
        'driver::read_only(&mut adapter, count)', 'if let Some(error) = adapter.cleanup_failure')),
    ('crates/mako-runtime/src/client.rs', (
        'if self.last_read { self.check_read_fence()?;', 'sessions.never_began(id, false).map_err(read_error)?',
        'resolve_issued(self.network.clone(), store, id, self.timeout)',
        'self.last_read = read_deadline.is_some()', 'client_last_read: &mut self.last_read',
        'driver::may_read_only(self.wrote,', 'self.handoff || self.receipt.is_some()',
        '*self.client_last_read = read_only',
        'if read_only { match commit::read_only(&mut effects)',
        'ticket.finish_read()', 'commit::coordinate(&mut effects)')),
    ('crates/mako-runtime/src/client.rs', (
        'impl ReadEffects for NativeEffects', 'fn descriptor(&self)', 'self.proposal.with_origin(origin)',
        'commit_time: CommitTime::new(timestamp, term)', 'members: self.remotes.members()', 'transaction.validate()?',
        'TransactionAction::ValidateRead(transaction.clone())', 'TransactionValue::ReadValidated')),
    ('crates/mako-runtime/src/prepared.rs', (
        'fn validate_read(', 'core::may_validate_read(self.phase, self.snapshot_only, self.wrote)',
        'protection.check()?; let mut participant', 'let rows = participant.validate()',
        'participant.prepared_rows(transaction.commit_time)',
        'if !rows.map_err(engine)?.is_empty()', 'let current = store.log.admit()?',
        'current.authority() != protection.authority()', 'current.check_read_time(transaction.commit_time.timestamp())?',
        'protection.check()?; self.last_progress',
        'Ok(TransactionValue::ReadValidated)')),
    ('crates/mako-runtime/src/log.rs', (
        'fn check_read_time(&self, at: MakoTimestamp)', 'let cutoff = self.state.index.lock().history.record.cutoff',
        'sto_rocksdb::history::above_cutoff(cutoff.max(gate.closed), at)', 'self.check() } fn close_history(')),
    ('crates/mako-runtime/src/gateway.rs', (
        'if !read && numbered.is_some() && run > 0', 'else if !read && numbered.is_none()',
        'let result = client.run(', 'if !read { transaction.gateway_receipt(')),
    ('crates/mako-runtime/src/gateway/numbered.rs', (
        'let permit = sessions.admit_session()?', 'let ticket = sessions.reserve(',
        '(!read && ticket.was_read)', 'core::Gateway::numbered(intent, group)',
        'self.local(worker, lane, &request, Some(id.token))', 'permit.check()?',
        'if read { ticket.finish_read()?; return Ok(result); }', 'sessions.respond(')),
    ('crates/mako-runtime/src/gateway_protocol.rs', (
        'fn read_error(error: Error)', 'ErrorCode::Transport | ErrorCode::Closed | ErrorCode::RouteChanged',
        'ErrorCode::CommittedFailure => { Error::new(ErrorCode::RouteChanged,',
        'fn read_reply(reply: Reply)', 'Reply::Error(error) => Reply::Error(read_error(error))',
        'core::UNKNOWN | core::ABORTED) => Reply::Error(Error::new(ErrorCode::RouteChanged,',
        'kind != core::GET || self.sequencer.pending_effect() || self.regroup',
        'let error = read_error(error)',
        'if self.session == 0 && matches!(error.code, ErrorCode::RouteChanged | ErrorCode::Busy)',
        'self.remaining(&attempt).is_ok_and(|left| left > delay)', 'attempt.endpoint = None',
        'self.sequencer.abandon_read()')),
    ('crates/mako-runtime/src/client.rs', (
        'fn check_read_fence(&self)', 'if self.fenced && self.last_read',
        'self.check_read_fence()?; let deadline = Instant::now().checked_add(self.timeout)',
        '.begin_inner(store.clone(), worker, None, Some(Standalone::Scan(deadline)),)',
        'tx.scan(target, bounds.0.clone(), bounds.1.clone(), reverse, limit)?; tx.commit()?',
        'self.check_read_fence()?; let error = read_error(error)',
        'if !matches!(error.code, ErrorCode::RouteChanged | ErrorCode::Busy)',
        'deadline.saturating_duration_since(Instant::now()) <= delay',
        'Err(after_abort(error, interrupted_read, transaction.abort()))',
        '(true, Ok(())) => read_error(error)', '(true, Err(failure)) => read_cleanup_error(failure)',
        'fn read_cleanup_error(error: Error) -> Error { Error::new(ErrorCode::Transport,',
        'return Err(after_abort(error, read_only, self.abort_inner()))',
        'Err(commit::ReadFailure::Cleanup(error)) => { self.fence_after_failure(false); return Err(read_cleanup_error(error))')),
    # Only this process can return an embedded read's unprepared lease
    # during demotion. No network dispatch can set the release bit.
    ('crates/mako-runtime/src/receiver.rs', (
        'struct Dispatch {', 'local_read_release: bool', 'store.health()?',
        'let status = store.log.replica_status(store.owner)', 'if !status.leader',
        'if work.local_read_release && matches!(&work.message, Some(Message::Participant(r))',
        'if r.stream.node == store.owner && r.action == Action::Abort) { return Ok(())',
        'store.check_snapshot_time(*timestamp)?; } return Err(Error::new(ErrorCode::RouteChanged,',
        'if recovered_term != Some(status.term) { service.restore(&store)?',
        'Message::Participant(request) => service.enqueue(',
        'fn dispatch(&self, message: Message, respond: Respond)',
        'message: Some(message), local_read_release: false', 'fn recover(&self)',
        'message: None, local_read_release: false', 'fn send(&self, mut work: Dispatch)',
        'self.payloads.reserve(size.unwrap_or(0))')),
    ('crates/mako-runtime/src/receiver.rs', (
        'fn deliver(&self, endpoint: &str, message: Message, timeout: Duration)',
        'let release = self.plain && matches!(&message, Message::Participant(r) if matches!(r.action, Action::Abort))',
        'let timeout = if release { timeout } else { self.remaining(timeout) }',
        'if self.plain && timeout.is_zero()', 'if endpoint != self.endpoint',
        'return self.network.call(endpoint, message, timeout)', 'self.service.send(Dispatch {',
        'message: Some(message), local_read_release: release', 'impl Transport for LocalTransport',
        'if self.deadline.is_some() && matches!(&message, Message::Participant(r) if matches!(r.action, Action::Abort))',
        'let reply = self.deliver(endpoint, message.clone(), timeout)',
        'if matches!(e.code, ErrorCode::Transport | ErrorCode::Closed)) || self.remaining(timeout).is_zero()',
        'return reply; } } self.deliver(endpoint, message, timeout)')),
    ('crates/mako-runtime/src/client/session.rs', (
        'sessions.reserve(id, state.ack, Kind::Client, term)',
        'sessions.reserve_body(id, state.ack, Kind::Client, term)',
        'let pin = self.pin.as_ref().expect(', 'if !self.handoff && pin.needs_prefix', '.ensure_sealable(pin)?')),
    ('crates/mako-runtime/src/client.rs', (
        'let first_write = !self.wrote', 'if first_write {', 'ticket.before_write(&this.store)?',
        'this.remotes.stage(target.owner, target.log_id, mutation, key, value)')),
    ('crates/sto-core/src/protocol/sessions.rs', (
        'read.ack = read.ack.max(self.live.ack)', 'read.numbers.pop_first()',
        'read.numbers.insert(self.id.attempt)')),
    ('crates/sto-core/src/protocol/sessions.rs', (
        'let ack = ack.max(prefix)', 'book.acknowledge(entries, id.session(), id.attempt, ack, 0, was_read)?',
        'leases.crosses_participant(id.incarnation, live.ack)', 'policy::compatible(',
        'needs_prefix: kind == Kind::Client && !policy::sealable(')),
]

for adapter, steps in CHECKPOINT_STEPS + READ_STEPS:
    ADAPTERS.setdefault(adapter, []).extend(steps)


def audit_checkpoint_order():
    for name, steps in CHECKPOINT_STEPS + READ_STEPS:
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
    for path, declaration in ((crate/'src/lib.rs', 'pub mod replica_address;'),
                              (BOOTSTRAP_ROOT/'src/lib.rs', 'mod address;')):
        if ('#[path = "../../replica_address.rs"]\n' + declaration) not in path.read_text():
            raise SystemExit(f'{path}: shared replica address mapping changed')
    # Module declarations cannot replace the canonical files via cfg/path/include.
    expected = {'admission','commit','contracts','epoch','history','journal','participant','range_lock','redo','remote','sessions','wire','verified'}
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
    if (ROOT/BOOTSTRAP_ENTRY).read_text() != (
            '#[path = "../src/bootstrap_core.rs"]\npub mod bootstrap_core;\npub mod bootstrap_proofs;\n'
            '#[path = "../../sto-rocksdb/src/creation_core.rs"]\npub mod creation_core;\npub mod bootstrap_prefix;\n'):
        raise SystemExit('Bootstrap policy mapping changed')
    production = host.core_code((BOOTSTRAP_ROOT/'src/lib.rs').read_text())
    if not re.search(r'(?:^|;)\s*pub mod bootstrap_core;', production) or production.count('mod bootstrap_core') != 1:
        raise SystemExit('Production bootstrap policy mapping changed')
    for name in ('src/bootstrap_core.rs', 'verification/bootstrap_proofs.rs', 'verification/bootstrap_prefix.rs'):
        path = BOOTSTRAP_ROOT/name
        audit_file(path, path.read_text())
    production = host.core_code((HISTORY_ROOT/'src/lib.rs').read_text())
    if not re.search(r'(?:^|;)\s*mod creation_core;', production) or production.count('mod creation_core') != 1:
        raise SystemExit('Production creation policy mapping changed')
    audit_file(ROOT/CREATION_CORE, (ROOT/CREATION_CORE).read_text())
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
        source = re.sub(r'\s+', '', (ROOT/name).read_text())
        for site in sites:
            if re.sub(r'\s+', '', site) not in source:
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
    ('driver skips a write-lock effect', 'driver.rs', 'if !effects.lock(member) {', 'if false {', 'driver', 'lock_all'),
    ('driver bypasses write lock barrier', 'driver.rs', '!lock_all(effects, count) || !effects.register()', '!effects.register()', 'driver', 'coordinate'),
    ('driver skips a read lock barrier', 'driver.rs', '!lock_all(effects, count) || !effects.read_time()', '!effects.read_time()', 'driver', 'read_only'),
    ('driver skips read time', 'driver.rs', '|| !effects.read_time()', '|| false', 'driver', 'read_only'),
    ('driver skips final read validation', 'driver.rs', 'if !effects.validate_read(member) {', 'if false {', 'driver', 'read_only'),
    ('driver skips cleanup after failed validation', 'driver.rs', 'if !effects.validate_read(member) {\n            cleanup(effects, count);', 'if !effects.validate_read(member) {', 'driver', 'read_only'),
    ('driver drops a conditional write result', 'driver.rs', '{ !wrote && !save_result }', '{ !wrote }', 'driver', 'may_read_only'),
    ('driver treats a write as a read', 'driver.rs', '{ !wrote && !save_result }', '{ !save_result }', 'driver', 'may_read_only'),
    ('participant validates an unlocked read', 'two_phase.rs', '{ matches!(phase, Phase::Locked) && !historical && !wrote }', '{ !historical && !wrote }', 'two_phase', 'may_validate_read'),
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
    ('shared voter defers journal sync', 'retention.rs', '    bound && unshared && transaction\n}',
     '    bound && transaction\n}', 'retention', 'defer_sync'),
    ('structural append defers journal sync', 'retention.rs', '    bound && unshared && transaction\n}',
     '    bound && unshared\n}', 'retention', 'defer_sync'),
    ('rows may exceed forced journal', 'retention.rs', '0 <= rows <= forced <= log.len() <= written',
     '0 <= rows <= written, 0 <= forced <= log.len() <= written', 'retention', 'local_recovery'),
    ('new WAL can survive a hole in the old one', 'retention.rs',
     'new.len() > 0 ==> old_cut == old.len(),', 'old_cut <= old.len(),', 'retention', 'wal_rotation'),
    ('one shard can apply beyond forced history', 'commit_history.rs',
     '0 <= a_cut <= through, 0 <= b_cut <= through,',
     '0 <= a_cut < states.len(), 0 <= b_cut <= through,', 'commit_history', 'independent_row_cuts'),
    ('sync acknowledges beyond forced prefix', 'retention.rs', 'sync ==> acknowledged <= forced,',
     'sync ==> acknowledged <= written,', 'retention', 'local_recovery'),
    ('defer independent participant votes', 'recovery.rs', '    single_database && participants == 1\n}',
     '    participants == 1\n}', 'recovery', 'local_transaction'),
    ('defer settings without a transaction', 'recovery.rs', '    single_database && participants == 1\n}',
     '    single_database && participants <= 1\n}', 'recovery', 'local_transaction'),
    ('replicated acknowledgement can exceed durable commit', 'commit_history.rs',
     'always_force ==> ack <= forced,', 'always_force ==> ack <= written,', 'commit_history', 'retained_ack'),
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
    ('cache evicts before durability', 'retention.rs',
     'index != 0 && index <= durable && index <= applied',
     'index != 0 && index <= applied', 'retention', 'may_evict'),
    ('cache evicts before application', 'retention.rs',
     'index != 0 && index <= durable && index <= applied',
     'index != 0 && index <= durable', 'retention', 'may_evict'),
    ('cache ignores entry budget', 'retention.rs',
     '    count <= entries && (count <= slots || (count == 1 && outstanding))\n}',
     '    count <= slots || (count == 1 && outstanding)\n}', 'retention', 'cache_fits'),
    ('cache allows multiple oversize commands', 'retention.rs',
     '    count <= entries && (count <= slots || (count == 1 && outstanding))\n}',
     '    count <= entries && (count <= slots || outstanding)\n}', 'retention', 'cache_fits'),
    ('handoff skips the first cached command', 'retention.rs',
     '0 <= j < cached.len() ==> #[trigger] cached[j] == log[split + j]',
     '0 < j < cached.len() ==> #[trigger] cached[j] == log[split + j]', 'retention', 'replay_cached_suffix'),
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
    ('reopen trusts an unselected reference', 'retention.rs',
     'if !named || index != cut.0 || term != cut.1', 'if index != cut.0 || term != cut.1',
     'retention', 'checkpoint_replay'),
    ('reopen mixes checkpoint generations', 'retention.rs',
     'if !named || index != cut.0 || term != cut.1', 'if !named || term != cut.1',
     'retention', 'checkpoint_replay'),
    ('reopen ignores the checkpoint term', 'retention.rs',
     'if !named || index != cut.0 || term != cut.1', 'if !named || index != cut.0',
     'retention', 'checkpoint_replay'),
    ('reopen tolerates a missing selected image', 'retention.rs',
     'if named || cut.0 != 0 || cut.1 != 0', 'if !named && (cut.0 != 0 || cut.1 != 0)',
     'retention', 'checkpoint_replay'),
    ('reopen skips equal position comparison', 'retention.rs',
     '            applied <= index\n', '            applied < index\n', 'retention', 'checkpoint_replay'),
    ('reopen replays a materialized command twice', 'retention.rs',
     'after: if restore { cut.0 } else { applied }', 'after: cut.0', 'retention', 'checkpoint_replay'),
    ('reopen rejects all selected checkpoints', 'retention.rs',
     'if applied > commit || cut.0 > commit', 'if named || applied > commit || cut.0 > commit',
     'retention', 'checkpoint_replay'),
    ('reopen omits the last committed command', 'retention.rs',
     'else { applied }, through: commit }', 'else { applied }, through: if commit > 0 { commit - 1 } else { 0 } }',
     'retention', 'checkpoint_replay'),
    ('crash acknowledges a future commit', 'retention.rs',
     'ack_at <= prefix, acknowledged <= commits[ack_at as int]',
     'ack_at < commits.len(), acknowledged <= commits[ack_at as int]',
     'retention', 'checkpoint_crash_prefix'),
    ('crash selects an unforced reference', 'retention.rs',
     'files < reference < switch,', 'files < switch,',
     'retention', 'checkpoint_crash_prefix'),
    ('crash exposes trim before selection', 'retention.rs',
     'let retained = if published { log.skip(next.0 as int) }',
     'let retained = if reference <= prefix { log.skip(next.0 as int) }',
     'retention', 'checkpoint_crash_prefix'),
    ('crash prunes receipts before selection', 'retention.rs',
     'switch < prune, switch < retire,', 'reference < prune, switch < retire,',
     'retention', 'checkpoint_crash_prefix'),
    ('crash discards old generation before publication', 'retention.rs',
     'switch < prune, switch < retire,', 'switch < prune, reference < retire,',
     'retention', 'checkpoint_crash_prefix'),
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

# Only the single-function controls use these smaller crate roots. Retain
# each production module intact, including its attributes and dependencies.
# Verus must also prove the unmutated target module in every such root.
CONTROL_IMPORTS = {
    'epoch_admission': (
        'bytes directory directory_proofs durable_codec durable_engine durable_kv durable_participant '
        'ghost_log leases participant routing routing_codec routing_codec_proofs routing_proofs '
        'sharding_partition sharding_placement storage transfer types'),
    'transaction_range_bridge': 'ghost_log sharding_partition sharding_placement transaction_core',
    'history_core': '', 'bootstrap_core': '', 'creation_core': '',
    'admission': '', 'two_phase': '', 'occ': '', 'replica': '', 'recovery': '', 'epochs': '', 'ranges': '',
    'journal': 'two_phase', 'driver': 'two_phase',
    'sessions': 'admission journal two_phase',
    'commit_history': 'driver journal two_phase',
    'progress': 'commit_history driver journal two_phase',
    'range_history': 'epochs ranges two_phase',
    'range_progress': 'commit_history driver epochs journal progress range_history ranges two_phase',
}


def control_root(source, module):
    wanted = {module, *CONTROL_IMPORTS[module].split()}
    # The source audits check the originals; copy only complete declarations
    # in their original order. A missing import is a hard compiler failure.
    declarations = list(re.finditer(r'(?m)(?:^#\[[^\n]+\]\n)*^pub mod (\w+);', source))
    kept = [m for m in declarations if m[1] in wanted]
    if len(kept) != len(wanted) or {m[1] for m in kept} != wanted:
        raise RuntimeError(f'{module}: control module declarations changed')
    attrs = re.findall(r'^#!\[.*\]$', source, re.M)
    return '\n'.join([*attrs, *(m[0] for m in kept)]) + '\n'


@dataclass(frozen=True)
class Control:
    name: str
    filename: str
    before: str
    after: str
    module: str
    function: str
    entry: str
    sources: dict[str, Path]

    def check(self, proof, *, original=False):
        # Keep the original module path and one mutation per invocation.
        # Never write through a symlink, including the private crate root.
        with tempfile.TemporaryDirectory(prefix='mako-upper-control-') as tmp:
            dest = Path(tmp)
            source = self.sources[self.filename].read_text()
            if source.count(self.before) != 1:
                raise RuntimeError(f'{self.name}: mutation site changed')
            for filename, original_path in self.sources.items():
                path = dest/filename
                path.parent.mkdir(parents=True, exist_ok=True)
                if filename == self.entry and self.module in CONTROL_IMPORTS:
                    path.write_text(control_root(original_path.read_text(), self.module))
                elif filename == self.filename and not original:
                    path.write_text(source.replace(self.before, self.after))
                else:
                    path.symlink_to(original_path)
            if self.entry not in self.sources:
                # Standalone legacy coordinator, retention and registry.
                (dest/self.entry).write_text(f'pub mod {self.module};\n')
            if original:
                proof('original-' + self.module, self.entry, cwd=dest, module=self.module)
            else:
                proof(self.name, self.entry, cwd=dest, reject=True,
                      module=self.module, function=self.function)


def controls(*, crash_prefix=False):
    verified = {'src/'+p.name: p for p in CORE.iterdir()}
    for name, filename, before, after, module, function in CONTROLS:
        checkpoint = module == 'retention' and function in ('checkpoint_replay', 'checkpoint_crash_prefix')
        if checkpoint != crash_prefix:
            continue
        if filename == 'coordinator.rs':
            sources = {'src/coordinator.rs': LEGACY/'legacy_coordinator.rs'}
        elif filename == 'retention.rs':
            sources = {'src/retention.rs': RETENTION}
        else:
            sources = verified
        yield Control(name, 'src/'+filename, before, after, module, function, 'src/mod.rs', sources)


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

def registry_controls():
    path = ROOT/'src/cluster/registry.rs'
    audit_file(path, path.read_text())
    for name, before, after, function in REGISTRY_CONTROLS:
        yield Control(name, 'registry.rs', before, after, 'registry', function, 'lib.rs',
                      {'registry.rs': path})

# The upper gate verifies the production policy source without compiling or
# linking RocksDB. Concrete iterator/codec obligations have component tests.
HISTORY_CONTROLS = [
    ('snapshot survives its exact age limit', 'verification/history_proofs.rs',
     'if caps.len() == 0 { elapsed < ceiling }', 'if caps.len() == 0 { elapsed <= ceiling }',
     'history_proofs', 'every_age_limit'),
    ('snapshot ignores a shorter remote limit', 'verification/history_proofs.rs',
     'timely(caps.drop_first(), if caps[0] < ceiling { caps[0] } else { ceiling }, elapsed)',
     'timely(caps.drop_first(), ceiling, elapsed)', 'history_proofs', 'every_age_limit'),
    ('pin admits an earlier saved vote', 'verification/history_proofs.rs',
     'Some(v) => !v.saved || !le(v.time, at)', 'Some(v) => true',
     'history_proofs', 'pinned_selection_step'),
    ('pin lets a preexisting reservation vote late', 'verification/history_proofs.rs',
     '(r.vote is Some && r.vote->Some_0.saved) || !le(t, at)', 'true',
     'history_proofs', 'pinned_selection_step'),
    ('compaction crosses a registered read between pages', 'verification/history_proofs.rs',
     'PinnedAction::Collect(cut, anchor) => le(cut, at)', 'PinnedAction::Collect(cut, anchor) => true',
     'history_proofs', 'pinned_selection_step'),
    ('trace allows a write between unconnected pages', 'verification/history_proofs.rs',
     'pinned_step(rows[i], #[trigger] actions[i], rows[i+1], at)', 'pinned_step(rows[i], #[trigger] actions[i], rows[i], at)',
     'history_proofs', 'pinned_selection_trace'),
    ('read closes across submitted vote', 'src/history_core.rs',
     'accept_cutoff(cut, at, pending) && accept_cutoff(cut, at, vote)', 'accept_cutoff(cut, at, vote)',
     'history_core', 'can_close'),
    ('read closes across decided vote', 'src/history_core.rs',
     'accept_cutoff(cut, at, pending) && accept_cutoff(cut, at, vote)', 'accept_cutoff(cut, at, pending)',
     'history_core', 'can_close'),
    ('missing final copy accepted', 'src/history_core.rs',
     'generation == 0 || match ready', 'generation == 0 || ready.is_none() || match ready',
     'history_core', 'grant_readable'),
    ('moved grant reads pre-copy rows', 'src/history_core.rs',
     'time.2 != 0 && at_or_before(time, at)', 'time.2 != 0', 'history_core', 'grant_readable'),
    ('commit ignores a participant floor', 'verification/history_proofs.rs',
     '!le(proposals[i], cuts[i]) && le(proposals[i], high)', 'le(proposals[i], high)',
     'history_proofs', 'commit_above_all_shards'),
    ('coordinator omits highest proposal', 'verification/history_proofs.rs',
     '!le(proposals[i], cuts[i]) && le(proposals[i], high)', '!le(proposals[i], cuts[i])',
     'history_proofs', 'commit_above_all_shards'),
    ('origin change lowers the chosen timestamp', 'verification/history_proofs.rs',
     'origin != 0, high.2 == 1', 'origin != 0',
     'history_proofs', 'commit_above_all_shards'),
    ('historical first vote after read', 'verification/history_proofs.rs',
     'AtBarrier::Later => !le(t, s.closed)', 'AtBarrier::Later => true',
     'history_proofs', 'complete_sharded_read'),
    ('shard omits pending participant', 'verification/history_proofs.rs',
     's.pending is Some && le(s.pending->Some_0, t)', 'true',
     'history_proofs', 'complete_sharded_read'),
    ('shard omits incomplete participant', 'verification/history_proofs.rs',
     's.unfinished is Some && le(s.unfinished->Some_0, t)', 'true',
     'history_proofs', 'complete_sharded_read'),
    ('shard releases an older pin after restart', 'verification/history_proofs.rs',
     '&& active[i].lease == request[i].lease', '&& true', 'history_proofs', 'missing_shard_discards_batch'),
    ('shard pin survives term change', 'verification/history_proofs.rs',
     '&& active[i].term == request[i].term', '&& true', 'history_proofs', 'missing_shard_discards_batch'),
    ('batch returns despite missing shard', 'verification/history_proofs.rs',
     'active.contains_key(i) && active[i].time == at', 'active[i].time == at',
     'history_proofs', 'missing_shard_discards_batch'),
    ('destination receipt precedes source freeze', 'verification/history_proofs.rs',
     'le(frozen, ready), le(cut, at)', 'le(cut, at)', 'history_proofs', 'moved_grant_selection'),
    ('move keeps a destination-only row', 'verification/history_proofs.rs',
     'value(source, last) == value(dest, copied)', 'true', 'history_proofs', 'moved_grant_selection'),
    ('cut ignores an accelerated vote', 'src/history_core.rs',
     'backing && (!accelerated || votes)', 'backing', 'history_core', 'installations_idle'),
    ('cut ignores a durable reservation', 'src/history_core.rs',
     'backing && (!accelerated || votes)', '!accelerated || votes', 'history_core', 'installations_idle'),
    ('restore ignores an advancing checkpoint', 'src/history_core.rs',
     'if restoring && same { Publication::Reuse }', 'if restoring { Publication::Reuse }', 'history_core', 'publication'),
    ('checkpoint overlays the old accelerated heads', 'src/history_core.rs',
     'else if accelerated { Publication::Rebuild }', 'else if accelerated { Publication::Direct }',
     'history_core', 'publication'),
    ('native cleanup keeps only exact floor matches', 'verification/history_proofs.rs',
     '!le(t, cut) || anchor == Some(t)), current: s.current',
     '!le(t, cut) || t == cut), current: s.current', 'history_proofs', 'native_selection'),
    ('read before the committed batch reached disk', 'verification/history_proofs.rs',
     'fn flushed(rows: Seq<Row>) -> State {\n    rows.last().state',
     'fn flushed(rows: Seq<Row>) -> State {\n    rows[0].state', 'history_proofs', 'accelerated_snapshot'),
    ('group receipt accepts another member', 'src/history_core.rs',
     'owner == member && local != 0', 'local != 0', 'history_core', 'routed_receipt'),
    ('group receipt from beyond the checkpoint', 'src/history_core.rs',
     'local <= shared && shared <= through', 'local <= shared', 'history_core', 'routed_receipt'),
    ('older setting hides a later change', 'src/history_core.rs',
     'else { local < saved || !change }', 'else { true }', 'history_core', 'latest_change'),
    ('setting has wrong group position', 'src/history_core.rs',
     '{ change && same_route }', '{ change }', 'history_core', 'latest_change'),
    ('cutoff moves a different database', 'verification/history_proofs.rs',
     'group.insert(id, Member { cutoff: cut, ..group[id] })',
     'group.insert(1u64, Member { cutoff: cut, ..group[id] })', 'history_proofs', 'member_advance'),
    ('cut regresses after window growth', 'src/history_core.rs',
     'if at_or_before(next, old) { old } else { next }', 'next',
     'history_core', 'choose_cutoff'),
    ('keep all forgets previous cutoff', 'src/history_core.rs',
     'Some(t) => t, None => return old', 'Some(t) => t, None => return (0, 0, 0)',
     'history_core', 'choose_cutoff'),
    ('cut passes an open read', 'src/history_core.rs',
     'if at_or_before(read, next) { next = read; }', 'if false { next = read; }',
     'history_core', 'choose_cutoff'),
    ('cut passes a saved unfinished vote', 'src/history_core.rs',
     'next = before_vote(locked);', 'next = locked;',
     'history_core', 'choose_cutoff'),
    ('cut ignores a valid advance', 'src/history_core.rs',
     'if at_or_before(next, old) { old } else { next }', 'old',
     'history_core', 'choose_cutoff'),
    ('strict predecessor skips one origin', 'src/history_core.rs',
     '(t.0, t.1, t.2 - 1)', '(t.0, t.1, 1)',
     'history_core', 'before_vote'),
    ('replica permits regression', 'src/history_core.rs',
     'at_or_before(old, next) && match vote', 'true && match vote',
     'history_core', 'accept_cutoff'),
    ('replica passes decided vote', 'src/history_core.rs',
     'Some(t) => !at_or_before(t, next),', 'Some(t) => true,',
     'history_core', 'accept_cutoff'),
    ('read at cutoff expires', 'src/history_core.rs',
     '{ at_or_before(cut, at) }', '{ !at_or_before(at, cut) }',
     'history_core', 'readable'),
    ('expired read succeeds', 'src/history_core.rs',
     '{ at_or_before(cut, at) }', '{ true }',
     'history_core', 'readable'),
    ('vote at retired deletion', 'src/history_core.rs',
     '    !at_or_before(proposed, cut)', '    at_or_before(cut, proposed)',
     'history_core', 'above_cutoff'),
    ('retire live anchor', 'src/history_core.rs',
     '{ deleted && at_or_before(time, cut) }', '{ at_or_before(time, cut) }',
     'history_core', 'retired_delete'),
    ('retire future delete', 'src/history_core.rs',
     '{ deleted && at_or_before(time, cut) }', '{ deleted }',
     'history_core', 'retired_delete'),
    ('accept zero suffix above cutoff', 'src/history_core.rs',
     'same || (zero && at_or_before(time, cut))', 'same || zero',
     'history_core', 'valid_suffix'),
    ('native bound ignores origin', 'src/history_core.rs',
     '4294967296u128 + (t.2 as u128)', '4294967296u128',
     'history_core', 'pack'),
    ('native low forgets equality', 'src/history_core.rs',
     'Some(cut + 1)', 'Some(cut)',
     'history_core', 'native_low'),
    ('compaction drops live anchor', 'verification/history_proofs.rs',
     '(anchor == Some(t) && s.versions[t].value is Some)', 'false',
     'history_proofs', 'permitted_selection'),
    ('compaction exposes predecessor of delete', 'verification/history_proofs.rs',
     '(anchor == Some(t) && s.versions[t].value is Some)', '(le(t, cut) && s.versions[t].value is Some)',
     'history_proofs', 'permitted_selection'),
    ('compaction drops a newer delete', 'verification/history_proofs.rs',
     '!le(t, cut) || (anchor', '(!le(t, cut) && s.versions[t].value is Some) || (anchor',
     'history_proofs', 'installed_vote_survives'),
    ('recovered vote loses lock generation', 'verification/history_proofs.rs',
     'generation: if state.current is None { 0 } else { r.generation }', 'generation: 0',
     'history_proofs', 'compact_protects_completion'),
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

def history_controls():
    sources = {'src/history_core.rs': HISTORY_ROOT/'src/history_core.rs'}
    sources.update({'verification/'+p.name: p for p in (HISTORY_ROOT/'verification').iterdir()})
    for control in HISTORY_CONTROLS:
        yield Control(*control, 'verification/history.rs', sources)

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

RECORD_CONTROLS = [
    ('create over a sealed learner', 'if !s.marker && s.create { return false; }', ''),
    ('implicit new database', 'else if !s.create || s.marker || s.data.is_some()', 'else if s.marker || s.data.is_some()'),
    ('empty record group', 's.request.group == 0 || s.request.node == u16::MAX', 's.request.node == u16::MAX'),
    ('empty creation settings', ' || s.request.bytes.is_empty()', ''),
    ('foreign recorded group', 'r.settings.group != s.request.group || ', ''),
    ('foreign recorded node', ' || r.settings.node != s.request.node', ''),
    ('missing initial roster', '|| s.request.initial.is_empty()', ''),
    ('empty founding voters', '|| s.request.roster.is_empty()', ''),
    ('ignore frozen voter mapping', 'if founding && !same_id(r.settings.roster, s.request.roster)', 'if false'),
    ('change voters at completion rename', 'Some(j) => s.marker || j.membership == 0,', 'Some(j) => s.marker,'),
    ('invent a membership entry', 'if j.membership > j.commit || (s.marker && j.membership != 0)', 'if s.marker && j.membership != 0'),
    ('admit a committed configuration during creation', ' || (s.marker && j.membership != 0)', ''),
    ('changed group label or placement', '!same_id(r.settings.initial, s.request.initial)', 'false'),
    ('freeze original group setting and tier', 's.marker && !same_id(r.settings.initial, s.request.initial)', '!same_id(r.settings.initial, s.request.initial)'),
    ('changed path, layout or parent', '!same_id(r.settings.bytes, s.request.bytes)', 'false'),
    ('changed creation mode', '(s.marker && r.direct != s.direct)', 'false'),
    ('substitute data after marking', 'if !same_id(data, r.id)', 'if false'),
    ('wrong group in header', 'if j.group != s.request.group || j.node != s.request.node', 'if j.node != s.request.node'),
    ('wrong server in header', ' || j.node != s.request.node || j.native.is_empty()', ' || j.native.is_empty()'),
    ('missing journal identity', ' || j.native.is_empty()', ''),
    ('accept a replacement journal with matching vote', 'same_id(pin, j.native) && ', ''),
    ('create over a missing pinned journal', 'else { return s.pin.is_none(); };', 'else { return true; };'),
    ('lose the seal on completion', '    } else {\n        s.marker\n    }', '    } else { true }'),
    ('drop application after pinning', 'same_id(pin, j.native) && (!s.marker || !s.direct || s.applied == 1)', 'same_id(pin, j.native)'),
]

# Mutate the executable file decisions as well as the independently
# specified ordering of durable effects. All use the same bootstrap entry.
PREFIX_CONTROLS = [
    ('creation_core', 'choose_record', 'accept both marker names',
     'Some(true) if !pending =>', 'Some(true) =>'),
    ('creation_core', 'choose_record', 'follow a foreign completion path',
     'Some(true) if !pending =>', 'Some(_) if !pending =>'),
    ('creation_core', 'private_history', 'private generation admits a settings record',
     '!logged && history_index == 0', 'history_index == 0'),
    ('creation_core', 'private_history', 'private generation inherits a cutoff',
     '!logged && history_index == 0', '!logged'),
    ('bootstrap_core', 'publication', 'read a staged tree',
     'if visible { return Source::Inspect; }', 'if visible || permitted { return Source::Inspect; }'),
    ('bootstrap_core', 'publication', 'ignore a later publication',
     'if dependent || !permitted', 'if !permitted'),
    ('bootstrap_core', 'data_source', 'replace a sealed generation',
     'publication(selected, pending || (create && !recorded), log)', 'publication(selected, pending || create, log)'),
    ('bootstrap_core', 'data_source', 'forget a surviving journal',
     'publication(selected, pending || (create && !recorded), log)',
     'publication(selected, pending || (create && !recorded), false)'),
    ('bootstrap_core', 'history_allowed', 'history at zero',
     '!saved || applied != 0', 'true'),
    ('bootstrap_core', 'journal_source', 'fill in schema after journal rename',
     'None => if !matches!(source, Source::Prepare) { return None; },', 'None => {},'),
    ('bootstrap_core', 'journal_source', 'accept foreign schema',
     'if !same_id(bytes, expected) { return None; }', 'if false { return None; }'),
    ('bootstrap_core', 'journal_source', 'restart an applied journal',
     'publication(log, pending, applied != 0)', 'publication(log, pending, false)'),
    ('bootstrap_core', 'allocation_owner', 'reuse allocation for a different header',
     'Some(group) => group == id,', 'Some(group) => true,'),
    ('bootstrap_core', 'allocation_owner', 'reserve as a non-founder',
     'None => founder,', 'None => true,'),
    ('bootstrap_core', 'check_reservation', 'adopt a different reserved group',
     'Some(id) => id == group,', 'Some(id) => true,'),
    ('bootstrap_prefix', 'bootstrap_crash_prefix', 'select data before CURRENT rename',
     'visible(k, 17, 22, d.id)', 'visible(k, 17, 21, d.id)'),
    ('bootstrap_prefix', 'bootstrap_crash_prefix', 'select journal before directory rename',
     'visible(k, 38, 45, header)', 'visible(k, 38, 44, header)'),
    ('bootstrap_prefix', 'bootstrap_crash_prefix', 'forget allocation before publication',
     'if 33 <= k < 48', 'if 33 <= k < 44'),
    ('bootstrap_prefix', 'bootstrap_crash_prefix', 'publish a different native journal ID',
     'native: d.native, node:', 'native: d.id, node:'),
    ('bootstrap_prefix', 'no_mixed_publication', 'ignore reservation before data',
     'if e.allocation is Some || !clean_history', 'if !clean_history'),
]


def bootstrap_controls(*, crash_prefix=False):
    controls = [('src/bootstrap_core.rs', 'bootstrap_core', 'decide', *c) for c in BOOTSTRAP_CONTROLS]
    controls.extend(('src/bootstrap_core.rs', 'bootstrap_core', 'check_record', *c) for c in RECORD_CONTROLS)
    # Exercise the crash invariant and ranking argument independently of
    # the executable decision's equivalence to its specification.
    controls.extend([
        ('verification/bootstrap_proofs.rs', 'bootstrap_proofs', 'progress',
         'never remove the marker', 'Step::Finish => Disk { marker: false, pin: Some(s.journal.unwrap().native), create: false, ..s },', 'Step::Finish => s,'),
        ('verification/bootstrap_proofs.rs', 'bootstrap_proofs', 'progress',
         'keep creation permission after sealing', 'pin: Some(s.journal.unwrap().native), create: false, ..s',
         'pin: Some(s.journal.unwrap().native), ..s'),
        ('verification/bootstrap_proofs.rs', 'bootstrap_proofs', 'progress',
         'finish without pinning', 'marker: false, pin: Some(s.journal.unwrap().native)', 'marker: false, pin: None'),
        ('verification/bootstrap_proofs.rs', 'bootstrap_proofs', 'safety',
         'redraw a published database ID', 'data: Some(s.record.unwrap().id), ..s', 'data: Some(d.id), ..s'),
        ('verification/bootstrap_proofs.rs', 'bootstrap_proofs', 'safety',
         'redraw a published group ID', 'group: s.record.unwrap().settings.group, native:', 'group: d.group, native:'),
        ('verification/bootstrap_proofs.rs', 'bootstrap_proofs', 'interrupted_finish',
         'allow foreign identity at the intermediate cut', 'let pinned = Disk { pin: Some(s.journal.unwrap().native)', 'let pinned = Disk { pin: Some(d.native)'),
        ('verification/bootstrap_proofs.rs', 'bootstrap_proofs', 'safety',
         'discard the journal on apply', 'Disk { applied: 1, ..s }', 'Disk { applied: 1, journal: None, ..s }'),
        ('verification/bootstrap_proofs.rs', 'bootstrap_proofs', 'stable_admission',
         'mark an established database for creation', 'Step::Open | Step::Refuse => s,',
         'Step::Open | Step::Refuse => Disk { marker: true, ..s },'),
    ])
    root = 'crates/raft-host/'
    sources = {root+p: BOOTSTRAP_ROOT/p for p in BOOTSTRAP_FILES}
    sources[CREATION_CORE] = ROOT/CREATION_CORE
    if not crash_prefix:
        for filename, module, function, name, before, after in controls:
            yield Control('bootstrap '+name, root+filename, before, after, module, function, BOOTSTRAP_ENTRY, sources)
        return
    files = {'bootstrap_core': root+'src/bootstrap_core.rs', 'creation_core': CREATION_CORE,
             'bootstrap_prefix': root+'verification/bootstrap_prefix.rs'}
    for module, function, name, before, after in PREFIX_CONTROLS:
        yield Control('bootstrap prefix '+name, files[module], before, after, module, function,
                      BOOTSTRAP_ENTRY, sources)
