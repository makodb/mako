#!/usr/bin/env python3
"""Source correspondence audit and semantic controls for the production core.

The native adapters remain trusted. This checks their entry points, not their
semantics. See docs/developer/upper-layer-contracts.md for that boundary.
"""
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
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
# Renamed adapter calls retain their explicit source correspondence.
ADAPTERS = {'crates/mako-kv/src/queued/reader.rs': ['mpsc::sync_channel::<Read>(1)',
                                         'ticket.disconnect_kind = ErrorKind::IOError',
                                         'thread.join()',
                                         'held.lock()'],
 'crates/mako-kv/src/runtime.rs': ['Command::CaptureReadView(scope)',
                                   'client.begin(',
                                   '_cleanup: Arc<Cleanup>',
                                   '_cleanup: self._cleanup.clone()',
                                   '_cleanup: cleanup.clone()',
                                   'begin_access(&self.shared, &self._cleanup, &self.readers, access)',
                                   'self.begin_sql_scoped(SqlScope::new(table, Vec::new())?)',
                                   'self.ensure_sql_read_view()?',
                                   'self.access.point(',
                                   'self.access.range(',
                                   'tx.get_routed(',
                                   'tx.mutate_routed(',
                                   'tx.scan_routed(',
                                   'tx.commit()',
                                   'client::resolve_transaction(',
                                   'Command::BindExclusionSource(source) => '
                                   'tx.bind_exclusion_source(source).map(|()| Response::Unit)',
                                   'if !matches!(self.access, TableScope::Raw)',
                                   'SQL sessions require certified read views',
                                   'tx.set_read_snapshot(snapshot)',
                                   'connection.inner.invalidate(',
                                   'self.readers.register_connection(&inner)?',
                                   'tx.export_connection().map(Response::Connection)',
                                   'tx.bind_connection_source(source)',
                                   'self.sql_scopes().map(|scopes| scopes.native())',
                                   'Some(scopes) => tx.capture_catalog_read_view(scopes)',
                                   'self.admit_sql_mutation(table, key)?',
                                   'scopes.scope_for_point(table, key)?',
                                   'self.admit_catalog_writes((scope, WriteMode::Shared).into())?',
                                   'tx.admit_catalog_writes(claims)',
                                   'Command::ExcludeReaders(scope) => '
                                   'tx.exclude_catalog_readers(scope).map(Response::Exclusion)',
                                   'tx.exclude_catalog_connections(scope).map(Response::Exclusion)',
                                   'self.alias_modes.get(&alias.serial()) != Some(&WriteMode::Reserved)',
                                   'self.checked_alias(alias)?',
                                   'self.call(Command::ExcludeAliasReaders(view))?',
                                   'tx.exclude_catalog_alias_readers(&alias).map(Response::Exclusion)',
                                   '.chain(self.alias_connections.values())',
                                   'self.call(Command::ExcludeAliasConnections(view))?',
                                   'tx.export_catalog_connection(&alias).map(Response::Connection)',
                                   'tx.bind_catalog_connection_source(&alias, source).map(|()| '
                                   'Response::Unit)',
                                   'tx.exclude_catalog_alias_connections(&alias).map(Response::Exclusion)',
                                   'let committing = matches!(command, Command::Commit);',
                                   'view.confirm_inherited(outcome);',
                                   'view.invalidate(w::Error::new(',
                                   'self.call(Command::CheckAliasReadSource(native))?;',
                                   '(source.inner.clone(), '
                                   'Some(Arc::new(alias_completion::AliasCompletion::new(self.id))))',
                                   'self.call(Command::CheckAliasReadSource(view))?;',
                                   'return source.get(alias.scope().table(), key);',
                                   'return source.scan(alias.scope().table(), lower, upper, reverse, 1);',
                                   'tx.bind_catalog_read_source(&alias, source).map(|()| Response::Unit)',
                                   'tx.check_catalog_read_source(&alias).map(|()| Response::Unit)',
                                   'tx.authority()',
                                   'authority: Option<u64>'],
 'crates/mako-kv/src/runtime/alias_completion.rs': ['enum State { Pending, Ready(Outcome), Failed(Error), }',
                                                    'State::Pending => Err(Error::new(ErrorKind::Busy, '
                                                    '"inherited alias completion is '
                                                    'pending",).with_transaction(self.id))',
                                                    'State::Failed(error) => Err(error.clone())',
                                                    'if !matches!(*state, State::Failed(_)) { *state = '
                                                    'State::Failed(error); }',
                                                    'State::Pending => *state = State::Ready(outcome)',
                                                    'State::Ready(prior) if *prior != outcome',
                                                    'State::Failed(Error::new(ErrorKind::IOError, "inherited '
                                                    'alias outcome changed").with_transaction(self.id),)'],
 'crates/mako-kv/src/runtime/aliases.rs': ['alias.transaction_id() == self.id',
                                           'view.scope() == &alias.scope().claim(WriteMode::Shared).scope',
                                           'self.alias_modes.entry(alias.serial())',
                                           'if mode == WriteMode::Reserved { *prior = mode; }',
                                           'self.readers.register_connection(&inner)?;',
                                           'self.alias_connections.insert(alias.serial(), '
                                           'connection.clone());',
                                           '(source.as_ref() as &dyn '
                                           'std::any::Any).downcast_ref::<NativeConnection>()',
                                           '!Arc::ptr_eq(&self.shared, &inner.shared)',
                                           'scopes.as_slice() == [alias.scope().clone()]',
                                           'self.alias_modes.keys().any(|serial| '
                                           'self.aliases[serial].scope() == native.scope())',
                                           'inner.check()?;',
                                           'self.call(Command::BindAliasConnection(native, '
                                           'inner.inner.clone()))?;',
                                           'if self.alias_modes.contains_key(&alias.serial()) { None }',
                                           '(source.as_ref() as &dyn '
                                           'std::any::Any).downcast_ref::<NativeReadView>()',
                                           '!source.alias || !Arc::ptr_eq(&self.shared, &source.shared)',
                                           'scopes.as_slice() == [scope.clone()]',
                                           'source.check()?;',
                                           'self.call(Command::BindAliasReadSource(native, '
                                           'source.inner.clone()))?;',
                                           'self.inherited_aliases.insert(alias.serial(), source);',
                                           'SuccessorState::WriterPending => return '
                                           'Ok(WriteAdmission::WriterBusy)',
                                           'SuccessorState::Changed => return '
                                           'Ok(WriteAdmission::SnapshotChanged)',
                                           'let inherited = self.inherited_source(alias).is_some();',
                                           'if let Some(exported) = '
                                           'self.alias_exports.remove(&alias.serial()) { '
                                           'self.prior_views.push(exported); }'],
 'crates/mako-kv/src/runtime/catalogs.rs': ['self.call(Command::AdmitCatalogs(modes.claims()))?',
                                            'modes.check_scopes(scopes)',
                                            'self.admitted.as_ref().and_then(|modes| modes.mode(&scope)) != '
                                            'Some(WriteMode::Reserved)'],
 'crates/mako-kv/src/runtime/readers.rs': ['Weak<RetainedReadView>',
                                           'ReadView for NativeReadView',
                                           '_cleanup: Arc<Cleanup>',
                                           'self.require_successor()?;',
                                           'Ok(admitted) => self.require_successor().and_then(',
                                           'Ok(()) => Ok(candidate)',
                                           'candidate.rollback()',
                                           'self.inner.successor_state()',
                                           'SuccessorState::WriterPending',
                                           'SuccessorState::Changed',
                                           'views[index].maintain(deadline)',
                                           'thread.join()',
                                           'Command::BindExclusionSource(self.inner.clone())',
                                           'Weak<RetainedConnection>',
                                           'ConnectionLease for NativeConnection',
                                           'Maintained::Connection',
                                           'connection.maintain(deadline)',
                                           'fn begin_session(',
                                           'Command::BindConnectionSource(self.inner.clone())',
                                           'self.successor(|candidate| candidate.admit_write_mode(mode))',
                                           'self.successor(|candidate| '
                                           'candidate.admit_catalog_writes(modes))',
                                           'candidate.capture_read_view().and_then(|()| admit(&mut '
                                           'candidate))',
                                           'fn begin_alias_session(&self) -> Result<Box<dyn Session>>',
                                           'if let Some(completion) = &self.completion { '
                                           'completion.outcome()?; }',
                                           'if let Some(completion) = &self.completion { return '
                                           'completion.outcome(); }',
                                           'completion.invalidate(convert(error).with_transaction(self.id));',
                                           'else { self.inner.invalidate(error); }',
                                           'if let Some(completion) = &self.completion { '
                                           'completion.confirm(outcome); }'],
 'crates/mako-kv/src/scope.rs': ['write_reservations::Scope::new(',
                                 'key.starts_with(self.prefix())',
                                 'self.end().as_ref() == Some(key)',
                                 'WriteAdmission::WriterBusy',
                                 'WriteAdmission::SnapshotChanged',
                                 'WriteAdmission::Capacity'],
 'crates/mako-kv/src/staged.rs': ['inner.rollback().err().unwrap_or(error).with_transaction(id)',
                                  'scope.check_point(table, key)',
                                  'scope.check_range(table, lower, upper)',
                                  'inner.admit_write_mode(mode)',
                                  'crate::scope::admission_result(admission)',
                                  'self.write_mode = Some(mode)',
                                  'pub fn exclude_readers(',
                                  'inner.sql_scopes() != expected',
                                  'self.admit_catalog_writes((scope.clone(), WriteMode::Reserved).into())?',
                                  'inner.exclude_catalog_readers(scope)',
                                  'Self::capture_scoped(source.begin_session()?, limits, Some(scopes))',
                                  'inner.exclude_catalog_connections(scope)',
                                  'inherited_views: BTreeMap<u64, std::sync::Arc<dyn crate::ReadView>>',
                                  'self.inherited_views.values().try_for_each(|view| view.check())',
                                  'self.changes.get(&key_owned).or_else(|| self.inherited.get(&key_owned))',
                                  'keys: self.changes.len(), inherited_keys: self.inherited.len(), '
                                  'inherited_bytes: self.inherited_bytes,',
                                  'let usage = verified::budget(&self.journal, request, self.limits).map_err(',
                                  'verified::install(&mut self.journal, &mut self.changes, key, '
                                  'value.map(<[u8]>::to_vec), backup, usage,);',
                                  'let staged = self.next_effect(target, &lower, &upper, reverse);',
                                  'if matches!(target, Target::Table(_)) { self.legacy_reads.set(true); }',
                                  'verified::healthy(&self.failed).map_err(Clone::clone)?;',
                                  'verified::poison(&mut self.failed, error.clone());',
                                  'pub fn commit(self) -> Result<()> { self.complete(true) }',
                                  'pub fn rollback(self) -> Result<()> { self.complete(false) }',
                                  'let id = self.id; verified::complete(&mut self, commit, id) '
                                  '.map_err(|(error, attempt)| error.with_transaction(attempt))',
                                  'fn validate_attempt(&mut self) -> Result<()> { self.healthy() }',
                                  'let result = self.flush_changes(inner.as_mut()); self.inner = Some(inner); result',
                                  'fn commit_attempt(&mut self) -> Result<()> { '
                                  'self.inner.take().expect("active staged session").commit() }',
                                  'fn rollback_attempt(&mut self) -> Result<()> { '
                                  'self.inner.take().expect("active staged session").rollback() }',
                                  'pub fn catalog_scopes(&self) -> Option<&SqlScopes> { self.scope.as_ref() '
                                  '}'],
 # Follow the staged wrapper into the shared executable policies. Both inherited
 # charges and the rollback path on failed validation must survive delegation.
 'crates/mako-kv/src/staged/verified.rs': [
     'let keys = r.keys as u128 + r.inherited_keys as u128 + new_key;',
     'let bytes = live + undo + r.inherited_bytes as u128;',
     'if keys > l.keys as u128 || entries > l.undo_entries as u128 || bytes > l.bytes as u128 { '
     'return Err(Cost { keys, entries, bytes }); }',
     'let validation = provider.validate_attempt();',
     'let staged = match validation { Ok(()) => provider.flush_attempt(), Err(e) => Err(e), };',
     'match staged { Ok(()) => provider.commit_attempt(), Err(operation) => match provider.rollback_attempt() { '
     'Ok(()) => Err(operation), Err(cleanup) => Err(cleanup), }, }',
     'Err(error) => Err((error,id)),'],
 'crates/mako-kv/src/staged/aliases.rs': ['self.alias_target(alias)?',
                                          'pub fn exclude_alias_readers(',
                                          'self.admit_alias_write(alias, WriteMode::Reserved)?',
                                          'self.call(|inner| inner.exclude_alias_readers(alias))',
                                          'self.call(|inner| inner.export_alias_connection(alias))',
                                          'self.call(|inner| inner.bind_alias_connection(alias, source))',
                                          'self.call(|inner| inner.exclude_alias_connections(alias))',
                                          'self.drop_inherited_alias(alias.serial());'],
 'crates/mako-kv/src/staged/retained.rs': ['export_read_view()',
                                           'inner.commit()',
                                           'inner.rollback()',
                                           'base.outcome()',
                                           'self.changes.clear()',
                                           'self.advance()',
                                           'self.base.begin_successor_mode(mode)?',
                                           'StagedSession::capture_scoped(inner, self.state.limits, '
                                           'self.state.scope.clone())?',
                                           'candidate.write_mode = Some(mode)',
                                           'let outcome = terminal_outcome(committing, &terminal);',
                                           'let outcome = terminal_outcome(false, &terminal);',
                                           'crate::error_kind::terminal(commit, result.as_ref().err().map(Error::kind)) '
                                           '.map(|committed| if committed { Outcome::Commit } else { Outcome::Abort })',
                                           'std::iter::once(&self.base).chain(self.alias_bases.values())',
                                           '.try_for_each(|view| view.check())',
                                           'self.legacy_access()?;',
                                           'let alias_only = !self.aliases.is_empty() && '
                                           '!self.legacy_reads.get();',
                                           'let original = if alias_only { None }',
                                           '(view.clone(), Some(alias.scope().clone().into()))',
                                           'self.inherited_views.clear();'],
 'crates/mako-kv/src/error_kind.rs': ['match failure { None => Some(commit), '
                                      'Some(ErrorKind::UnknownCommit) => None, '
                                      'Some(ErrorKind::CommittedFailure) => Some(true), '
                                      '_ => Some(false), }'],
 'crates/mako-kv/src/staged/retained_aliases.rs': ['state.handle != *writer',
                                                   'let inner = self.base.begin_alias_session()?;',
                                                   'StagedSession::capture_scoped(inner, self.state.limits, '
                                                   'self.base_scope.clone())?;',
                                                   'candidate.extend_catalog_scopes(desired)? != '
                                                   'crate::CatalogAdmission::Admitted',
                                                   'inner.inherit_catalog_alias(old.scope().clone(), '
                                                   'source.clone())',
                                                   'alias.transaction_id() != id || alias.scope() != '
                                                   'old.scope() || '
                                                   'candidate.aliases.contains_key(&alias.serial())',
                                                   'self.state.inherited.iter().chain(self.state.changes.iter())',
                                                   'candidate.inherited.insert(',
                                                   'predecessor: Some(old.clone())',
                                                   'candidate.admit_alias_write(&selected, mode)',
                                                   'Err(operation) => match candidate.rollback()',
                                                   'state.predecessor.as_ref() == Some(source)',
                                                   'self.inherited_views.remove(&serial);',
                                                   'let inherited = next_in(&self.inherited, target, lower, '
                                                   'upper, reverse);',
                                                   'private.0 .1 >= inherited.0 .1',
                                                   'private.0 .1 <= inherited.0 .1',
                                                   'pub fn begin_alias_reader(&mut self) -> '
                                                   'Result<StagedSession>',
                                                   'if self.state.aliases.is_empty()',
                                                   'self.begin_alias_attempt(None)',
                                                   'self.begin_alias_attempt(Some((writer, mode)))',
                                                   'if let Some((writer, mode)) = writer { let selected = '
                                                   'candidate.successor_alias(writer)?; '
                                                   'candidate.admit_alias_write(&selected, mode)?; }'],
 'crates/mako-rocksdb/src/runtime.rs': ['RuntimeBackend::open_config_checked_with_peers(',
                                        'self.0.begin()',
                                        'self.0.resolve(id)'],
 'crates/mako-runtime/src/alias_connection_claim.rs': ['reader.origin != origin || reader.alias != '
                                                       'Some(alias)',
                                                       'state.readers.check_reader(reader.id, origin, '
                                                       'state.writers.is_ready())?',
                                                       'state.connections.acquire_alias_reader(origin, '
                                                       'alias, reader.scope().clone(), true,)?',
                                                       'let mut output = None;',
                                                       'state.connection_guards.contains_key(&acquired.id.serial)',
                                                       'state.connections.release_reader(acquired.id, '
                                                       'origin, true)?',
                                                       'state.connection_guards.insert(acquired.id.serial, '
                                                       'Arc::downgrade(&guard));',
                                                       'output = prior.upgrade();',
                                                       'state.failure = Some(error.clone());',
                                                       'protection.check()?;'],
 'crates/mako-runtime/src/alias_reader_claim.rs': ['let mut output = None',
                                                   'self.with_state(',
                                                   '.acquire_alias_reader(origin, alias, scope.clone(), '
                                                   'true)?',
                                                   'if acquired.newly_acquired',
                                                   'state.guards.contains_key(&acquired.id.serial)',
                                                   'state.readers.release_reader(acquired.id, origin, true)?',
                                                   'Arc::downgrade(&guard)',
                                                   'output = prior.upgrade()',
                                                   'state.failure = Some(error.clone())',
                                                   'protection.check()?',
                                                   'Arc::new(Reader::new_alias('],
 'crates/mako-runtime/src/application.rs': ['result.validate(owner, durable)?', 'journal::transition('],
 'crates/mako-runtime/src/catalog_alias_connections.rs': ['if self.catalog_views.pending()',
                                                          'let alias = '
                                                          'slot.alias.as_ref().ok_or_else(invalid)?;',
                                                          'matches!(operation, Operation::ExcludeConnections '
                                                          '{ .. }) && !alias.is_writable()',
                                                          'store.writer_claims.capture_alias_connection(origin, '
                                                          'serial, &slot.reader, &protection,)?',
                                                          'store.connections.renew(id)?;',
                                                          'slot.exported_connection = Some(id);',
                                                          'source.map(|id| '
                                                          'store.connections.get(id)).transpose()?',
                                                          'connection.claim(descriptor.scope())',
                                                          'store.writer_claims.exclude_alias_connections('],
 'crates/mako-runtime/src/catalog_alias_writers.rs': ['slot.reader.point(access, key)?'],
 'crates/mako-runtime/src/catalog_connection_client.rs': ['this.check_catalog_view(alias)?;',
                                                          'this.maintain_read_view()?;',
                                                          'this.remotes.export_catalog_connections(owners, '
                                                          '&alias.descriptor)?;',
                                                          'this.prior_connections.push(connection.clone());',
                                                          'Arc::ptr_eq(prior, &source)',
                                                          'this.writer_claims.iter().any(|claim| claim.scope '
                                                          '== *alias.scope())',
                                                          'source.exclusion_sources(&alias.scope().clone().into(), '
                                                          'owners)?;',
                                                          'let readers = '
                                                          'self.exclude_catalog_alias_readers(alias)?;',
                                                          'if readers != Admission::Granted',
                                                          'this.remotes.exclude_catalog_alias_connections(owners, '
                                                          '&alias.descriptor, sources,)?;',
                                                          'started.elapsed() >= '
                                                          'Duration::from_millis(crate::prepared::IDLE_MILLIS '
                                                          '/ 2)'],
 'crates/mako-runtime/src/catalog_view_client.rs': ['pub fn exclude_catalog_alias_readers(',
                                                    'this.check_catalog_view(alias)?',
                                                    'claim.scope == *alias.scope() && claim.mode == '
                                                    'sto_core::protocol::write_reservations::Mode::Reserved',
                                                    'this.remotes.exclude_catalog_alias_readers(',
                                                    'deadline(started)?',
                                                    'pub fn check_catalog_read_source(',
                                                    'pub fn bind_catalog_read_source(',
                                                    'this.catalog_read_sources.get(&alias.serial())',
                                                    'Arc::ptr_eq(prior, &source)',
                                                    'this.writer_claims.iter().any(|claim| claim.scope == '
                                                    '*alias.scope())',
                                                    'source.exclusion_sources(&alias.scope().clone().into(), '
                                                    'owners)?;',
                                                    'this.catalog_read_sources.insert(alias.serial(), '
                                                    '(source, sources));',
                                                    'this.catalog_read_sources.get(&alias.serial()).map(|(_, '
                                                    'sources)| sources)'],
 'crates/mako-runtime/src/catalog_views.rs': ['reader: Arc<crate::writer_claims::Reader>',
                                              'self.catalog_views.slots.get(&serial).map(|slot| '
                                              'slot.reader.clone()).unwrap_or(reader)',
                                              'store.writer_claims.try_capture_alias_reader(self.writer_origin(), '
                                              'serial, descriptor.scope(), &protection,)?',
                                              'Operation::ExcludeReaders { source }',
                                              'slot.alias.as_ref().is_some_and(sto::CatalogAlias::is_writable)',
                                              'view.completed_reader(descriptor.scope())',
                                              'store.writer_claims.exclude_alias(',
                                              'store.read_views.export_catalog(slot.view.clone(), '
                                              '&protection, origin, reader.clone())?',
                                              'slot.reader.check(&protection)?',
                                              'connection: '
                                              'Option<Arc<crate::writer_claims::ConnectionClaim>>',
                                              'self.slots.values().filter_map(|slot| '
                                              'slot.exported_connection)'],
 'crates/mako-runtime/src/catalog_writers.rs': ['pub fn admit_scoped_write(',
                                                'self.admit_catalog_writes(claim.into())',
                                                'self.remotes.read_view_admission(&owners)?',
                                                'Action::AcquireWriter',
                                                'self.undo_writer_changes(&acquired, &promoted)?',
                                                'let cancelled = self.retract_writer_claims(acquired)',
                                                'reverted.and(cancelled)',
                                                'Action::PromoteWriter { owner, claim: claim.clone(), }',
                                                'let reverted = self.revert_writer_promotions(promoted)',
                                                'Action::ConfirmWriterPromotion',
                                                'owners != self.remotes.owners()',
                                                'self.writer_claims = desired.into_vec()',
                                                'let desired = ClaimSet::new(desired)?',
                                                '(self.writer_admitted && self.writer_claims.is_empty()) || '
                                                '(self.writes && changes.iter().any(|(_, promotion)| '
                                                '!promotion))'],
 'crates/mako-runtime/src/claim_guard_set.rs': ['registry.acquire_readers(origin, scopes, true)?',
                                                'reader.newly_acquired',
                                                'registry.release_reader(reader.id, origin, true)?',
                                                '*slot = prior.upgrade()',
                                                'if slot.is_none()',
                                                'guards.insert(reader.id.serial, Arc::downgrade(&guard))'],
 'crates/mako-runtime/src/client.rs': ['remote::Remotes',
                                       'impl Effects for NativeEffects',
                                       'commit::coordinate(&mut effects)',
                                       'TransactionAction::Lock',
                                       'TransactionAction::Prepare',
                                       'Record::Begin',
                                       'Record::Decide',
                                       'self.cancel_unprepared(',
                                       'store.release_quarantine(id)',
                                       'self.store.quarantine_transaction(',
                                       'self.registration = Some(transaction.clone())',
                                       'Action::CancelWriter',
                                       'Action::RevertWriterPromotion',
                                       'let started = Instant::now()',
                                       'started.elapsed() >= '
                                       'Duration::from_millis(crate::prepared::IDLE_MILLIS / 2)',
                                       'pub fn bind_exclusion_source(',
                                       'Arc::ptr_eq(prior, &source)',
                                       'this.accessed || this.writes',
                                       'source.exclusion_sources(scope, owners)?',
                                       'this.exclusion_source = Some((source, sources))',
                                       'pub fn exclude_readers(',
                                       'this.remotes.exclude_readers(owners, &claim.scope, sources)?',
                                       'if self.read_view_requested || self.accessed',
                                       'if this.read_snapshot.is_some()',
                                       'historical reads cannot capture a certified view',
                                       'this.remotes.export_connections(owners)?',
                                       'connection.activate(outcome)',
                                       'connection.activate(Outcome::Abort)',
                                       'connection.abandon_pending()',
                                       'this.read_scopes.as_ref().is_none_or(|scopes| '
                                       '!scopes.contains_scope(&claim.scope))',
                                       'admission::historical_attempt(',
                                       'admission::historical_route('],
 'crates/mako-runtime/src/connection_exclusion.rs': ['held.claim.mode != Mode::Reserved || '
                                                     'held.promotion_pending',
                                                     'state.readers.state(actual, origin)?',
                                                     'actual.phase != Phase::Active',
                                                     'held.connection_source != source',
                                                     'state.connections.advance(gate, origin, true, true)?',
                                                     'connection.source_under(&state.connections, '
                                                     '&held.claim.scope)?',
                                                     'state.connections.request(origin, '
                                                     'held.claim.scope.clone(), exemption, true, true,)?',
                                                     'held.connection_exclusion = Some(gate)',
                                                     'held.connection_source = source',
                                                     'self.exclude_connection_owner(held, origin, None, '
                                                     '(source, connection), protection)',
                                                     'self.exclude_connection_owner(held, origin, '
                                                     'Some(alias), source, protection)',
                                                     'held.exclusion_alias != alias',
                                                     'state.connections.request_alias(origin, alias, '
                                                     'held.claim.scope.clone(), exemption, true, true)?'],
 'crates/mako-runtime/src/connection_exclusion_client.rs': ['Arc::ptr_eq(prior, &source)',
                                                            'source.exclusion_sources(scope, owners)?',
                                                            'this.connection_source = Some((source, '
                                                            'sources))',
                                                            'readers != Admission::Granted',
                                                            'started.elapsed() >= '
                                                            'Duration::from_millis(crate::prepared::IDLE_MILLIS '
                                                            '/ 2)',
                                                            'this.accessed || this.writes || '
                                                            '!this.writer_claims.is_empty()',
                                                            'let readers = '
                                                            'self.exclude_catalog_readers(scope.clone())?',
                                                            'this.remotes.exclude_connections(owners, '
                                                            '&scope, sources)?'],
 'crates/mako-runtime/src/connection_lease.rs': ['Mutex<Registry<Arc<Connection>>>',
                                                 'store.connection_authority(protection)?',
                                                 'registry.reserve(origin, payload, now, LEASE_MILLIS)',
                                                 'registry.complete(raw(id), origin, outcome, now, true)',
                                                 'registry.get(raw(id), now, true)',
                                                 'registry.renew_with(',
                                                 'registry.close(raw(id), now)',
                                                 'connection.check()?',
                                                 'store.writer_claims.capture_connections(origin, reader, '
                                                 'protection)?',
                                                 'pub(crate) fn export_alias(',
                                                 'let authority = store.connection_authority(protection)?;',
                                                 'claims: vec![claim], scopes: scope.into()',
                                                 'payload.check()?;'],
 'crates/mako-runtime/src/gateway.rs': ['client.run(', 'transaction.gateway_receipt('],
 'crates/mako-runtime/src/gateway_client.rs': ['crate::gateway_protocol::GatewayClient'],
 'crates/mako-runtime/src/gateway_protocol.rs': ['core::Request', 'core::COMMITTED'],
 'crates/mako-runtime/src/log.rs': ['impl<C: Into<Mode>> Journal for Log<C>',
                                    'Mode::Local',
                                    'Mode::Raft',
                                    'journal::transition(',
                                    'binding.host.propose(',
                                    'ProposalStatus::Applied',
                                    'journal::acknowledge(',
                                    'recovery::materialized_replay(',
                                    'recovery::materialized_checkpoint(',
                                    'self.flush_locked('],
 'crates/mako-runtime/src/log/materialization.rs': ['recovery::materialization_batch(',
                                                    'application.apply_batches(',
                                                    'gate.materialization.clear()'],
 'crates/mako-runtime/src/manager/log.rs': ['impl StateMachine for Machine',
                                            'batch.revision == state.revision',
                                            'host.read_barrier(',
                                            'ProposalStatus::Applied',
                                            'file.sync_all()'],
 'crates/mako-runtime/src/manager/registry.rs': ['core::allocate(',
                                                 'core::activate(',
                                                 'core::drain(',
                                                 'core::seal(',
                                                 'core::cancel(',
                                                 'core::retire(',
                                                 'self.log.save_registry(',
                                                 'actor.retirement_status(',
                                                 'core::can_reconfigure(',
                                                 'core::replica_complete('],
 'crates/mako-runtime/src/membership.rs': ['core::accept_version(',
                                           'core::can_coordinate(',
                                           'core::can_participate(',
                                           'store.epochs.cut()',
                                           'store.epochs.drained(',
                                           'e.unresolved()',
                                           'crate::client::resolve_transaction('],
 'crates/mako-runtime/src/migration_ranges.rs': ['impl contract::RangeLocks for Provider',
                                                 'impl contract::RangeGuard for Guard',
                                                 'self.inner.enter()',
                                                 'active.io.point(',
                                                 'active.io.range('],
 'crates/mako-runtime/src/migration_storage.rs': ['crate::migration_ranges::scan(',
                                                  'crate::migration_ranges::point(',
                                                  'commit::coordinate(&mut effects)'],
 'crates/mako-runtime/src/prepared.rs': ['reader.action(&request.action)?',
                                         'self.reader_claim.take()',
                                         'self.reader_claim.clone()',
                                         'reader.check(protection)?',
                                         'impl ParticipantEngine for NativeEngine',
                                         'outcome == Outcome::Commit',
                                         'self.prepared_rows.as_ref().expect("committed export has frozen '
                                         'redo").len()',
                                         'core::begin_prepare(',
                                         'core::prepared(',
                                         'core::finish(',
                                         'Record::Prepare',
                                         'Record::Complete',
                                         'participant.prepared_rows(',
                                         'store.journal.lookup(id)?',
                                         'self.id = Some(id)',
                                         'self.lease == transaction.member(store.owner).map(|member| '
                                         'member.lease)',
                                         'Record::PrepareWriter',
                                         'Record::PrepareExclusive',
                                         'held.exclusion.is_some()',
                                         'store.writer_claims.before_lock(',
                                         'held.id != id',
                                         'store.writer_claims.prepare(',
                                         'store.writer_claims.restore(',
                                         'store.writer_claims.acquire(',
                                         'store.writer_claims.promote(',
                                         'store.writer_claims.confirm_promotion(',
                                         'store.writer_claims.revert_promotion(',
                                         'held.promotion_pending',
                                         'store.writer_claims.renew(',
                                         'store.writer_claims.cancel(',
                                         'store.writer_claims.finish(',
                                         'self.finish_writer()?',
                                         'self.staged_writes = true',
                                         'self.captured_view = true',
                                         'if aborted.is_ok() && !frozen',
                                         'Duration::from_millis(IDLE_MILLIS)',
                                         'Action::ExcludeReaders { owner, scope, source }',
                                         'source.map(|id| store.read_views.get(id)).transpose()?',
                                         'view.completed_reader(scope)',
                                         'store.writer_claims.exclude(held, origin, *source, '
                                         'reader.as_deref(), protection)?',
                                         'self.staged_writes || self.captured_view',
                                         'historical_prepare(self.snapshot_only)',
                                         'snapshot participant cannot prepare',
                                         'exported_connection: Option<ConnectionLeaseId>',
                                         'self.exported_connection = Some(connection)',
                                         'Record::PrepareConnectionExclusive',
                                         'held.connection_exclusion.is_some()',
                                         'saved prepared ownership differs from retained ownership',
                                         'source.map(|id| store.connections.get(id)).transpose()?',
                                         'store.writer_claims.exclude_connections(held, origin, *source, '
                                         'claim, protection)?',
                                         'reader_claim: Option<crate::writer_claims::Readers>',
                                         'store.writer_claims.capture_readers(origin, &scopes, protection)',
                                         'let saved_writers = prepared.saved_writers()?',
                                         'writer.excludes_readers()',
                                         '!self.writer_claims.iter().any(|held| { write.access.table.table '
                                         '== held.claim.scope.table() && '
                                         'write.key.starts_with(held.claim.scope.prefix()) })',
                                         'self.reader_claim.as_ref().is_none_or(|reader| '
                                         'reader.find(scope).is_none())',
                                         'store.connections.complete(connection, origin, outcome)',
                                         'self.reader_claim.as_ref().ok_or_else(invalid)?',
                                         '!self.captured_view',
                                         '!matches!(self.phase, Phase::Executing) || self.snapshot_only',
                                         'writer.excludes_readers(), writer.excludes_connections()',
                                         'connection.claim(scope)',
                                         '.chain(self.catalog_views.connection_exports())',
                                         'admission::historical_prepare(',
                                         'admission::historical_operation('],
 'crates/mako-runtime/src/read_view.rs': ['reader.point(&access, &key)?',
                                          'reader.range(&access, &lower, &upper)?',
                                          'reader.check(&view.protection)?',
                                          'Registry::new(',
                                          'registry.reserve(',
                                          'registry.complete(',
                                          'registry.get(',
                                          'view.native.read_view_facts()',
                                          'own_mutations: Mutex::new(None)',
                                          'saved.is_some_and(|count| count != own_mutations)',
                                          'registry.renew_with(',
                                          'registry.close(',
                                          'registry.sweep(',
                                          'view.protection.check()',
                                          'view.native.check_lifetime()',
                                          'view.protection.point(',
                                          'view.protection.range(',
                                          'pub(crate) fn completed_reader(',
                                          'self.own_mutations.lock().is_none()',
                                          'reader.check(&self.protection)?',
                                          'reader: Option<crate::writer_claims::Readers>',
                                          'let reader = reader.find(scope).ok_or_else('],
 'crates/mako-runtime/src/reader_set.rs': ['BoundRequest::decode(request)',
                                           '!self.scopes.contains_scope(&claim.scope)',
                                           'Action::ExcludeReaders { scope, .. }',
                                           '!self.scopes.contains_scope(scope)',
                                           'Action::ExcludeConnections { scope, .. }'],
 'crates/mako-runtime/src/receiver.rs': ['Lane::new(',
                                         'prepared::transaction(&mut lane, request)',
                                         'entry.unresolved()',
                                         'store.writer_claims.begin_recovery()?',
                                         'store.writer_claims.finish_recovery()?',
                                         'store.connections.clear()'],
 'crates/mako-runtime/src/replication.rs': ['host.change_membership_at(',
                                            'host.read_barrier(',
                                            'registry.receipts.get(',
                                            'membership.snapshot()'],
 'crates/mako-runtime/src/retained_client.rs': ['Phase::Pending',
                                                'Phase::Ready(outcome)',
                                                'Phase::Failed(error.clone())',
                                                'state.resources.take()',
                                                'remotes.all(ReadViewAction::Check',
                                                'remotes.all(ReadViewAction::Renew',
                                                'remotes.successor_state(',
                                                'protection.check()',
                                                'protection.captured_route(',
                                                'protection.segments(',
                                                'pub(crate) fn exclusion_sources(',
                                                'self.scope.as_ref() != Some(scope)',
                                                'remotes.source_leases()',
                                                'sources.keys().copied().collect::<Vec<_>>() != owners'],
 'crates/mako-runtime/src/retained_connection.rs': ['Phase::Pending',
                                                    'Phase::Ready(outcome)',
                                                    'Phase::Failed(error.clone())',
                                                    'state.resources.take()',
                                                    'authority.check()',
                                                    'remotes.all(ConnectionLeaseAction::Check',
                                                    'remotes.all(ConnectionLeaseAction::Renew',
                                                    'state.try_lock()',
                                                    'Self::fail(state, error)',
                                                    'self.scope != *scope',
                                                    '.source_leases(owners)?',
                                                    'Self::operate(&mut state, ConnectionLeaseAction::Check, '
                                                    'Instant::now() + self.timeout,)?'],
 'crates/mako-runtime/src/rpc.rs': ['impl sto_core::protocol::contracts::Transport for Network'],
 'crates/mako-runtime/src/scoped_connection.rs': ['self.claims.check_connection(self.id, self.origin)',
                                                  'self.claims.release_connection(self.id, self.origin)',
                                                  'registry.completed_source(self.id, self.origin, scope, '
                                                  'true, true)'],
 'crates/mako-runtime/src/scoped_reader.rs': ['claims: Arc<Claims>',
                                              'id: ReaderId',
                                              'origin: Origin',
                                              'self.claims.check_reader(self.id, self.origin)',
                                              'self.claims.release_reader(self.id, self.origin)',
                                              'key.starts_with(self.scope.prefix())',
                                              'table.warehouse == 0',
                                              'pub(super) fn source_under(',
                                              'registry.completed_source(self.id, self.origin, scope, true, '
                                              'true)',
                                              'pub(super) alias: Option<u64>',
                                              'reader.alias = Some(alias)'],
 'crates/mako-runtime/src/storage.rs': ['shared: Arc<ProtectionState>',
                                        'self.shared.permit.check()',
                                        'self.shared._pin',
                                        'self.read_views.clear()',
                                        'protection.shared.permit.authority()',
                                        'Arc::ptr_eq(&protection.shared.fault, &self.fault)',
                                        'status.group != self.group',
                                        'status.term != self.term.unwrap_or(0)',
                                        'self.connections.clear()'],
 'crates/mako-runtime/src/writer_claims.rs': ['registry: Mutex<State>',
                                              'writers: Registry',
                                              'readers: reader_exclusion::Registry',
                                              'guards: BTreeMap<u64, Weak<Reader>>',
                                              'state.readers.release_reader(id, origin, true)',
                                              'state.readers.check_reader(',
                                              'state.readers.begin_recovery()',
                                              'state.readers.finish_recovery()',
                                              'Registry::new(',
                                              'crate::receiver::fresh_lease()',
                                              'crate::prepared::IDLE_MILLIS',
                                              'self.registry.lock()',
                                              'self.started.elapsed()',
                                              'protection.check()',
                                              'r.acquire(',
                                              'r.promote(',
                                              'r.confirm_promotion(',
                                              'r.revert_promotion(',
                                              'held.id = id',
                                              'held.promotion_pending = true',
                                              'held.promotion_pending = false',
                                              'r.renew(',
                                              'state.writers.prepare(',
                                              'registry.prepare(gate, origin, true, true)?',
                                              '(held.exclusion, &mut state.readers)',
                                              '(held.connection_exclusion, &mut state.connections)',
                                              'state.readers.restore(',
                                              'state.readers.finish(gate, origin, true)',
                                              'state.failure = Some(error.clone())',
                                              'held.exclusion',
                                              'saved.phase != Phase::Active',
                                              'saved.phase == Phase::Uncertain',
                                              'cancel_before_effects(',
                                              'finish(held.id, origin, true)',
                                              'begin_recovery()',
                                              'finish_recovery()',
                                              '.restore(origin, claim.scope.clone(), claim.mode)',
                                              'pub(crate) fn exclude(',
                                              '.check_reserved(held.id, origin, &held.claim.scope, now, '
                                              'true)?',
                                              'held.exclusion_source != source',
                                              'state.readers.advance(gate, origin, true, true)?',
                                              'reader.source_under(&state.readers, &held.claim.scope)?',
                                              'held.exclusion = Some(gate)',
                                              'held.exclusion_source = source',
                                              'Exclusion::Capacity => Ok(Admission::Capacity)',
                                              'reader.origin != origin',
                                              'state.connections.check_reader(',
                                              'state.connections.release_reader(',
                                              'state.connections.begin_recovery()?',
                                              'state.connections.finish_recovery()?',
                                              'self.connection_exclusion.is_some() && '
                                              'self.exclusion.is_none()',
                                              'held.check_exclusion_shape()?',
                                              'connection_exclusion && !reader_exclusion',
                                              'state.connections.restore(origin, claim.scope.clone())?',
                                              'state.connections.state(gate, origin)?',
                                              'state.connections.finish(gate, origin, true)?',
                                              'state.readers.request(origin, held.claim.scope.clone(), '
                                              'exemption, true, true,)',
                                              'held.exclusion_alias != alias',
                                              'claim_guard_set::capture(connections, connection_guards, '
                                              'origin, scopes, &mut output,',
                                              'state.readers.check_reader(reader.id, origin, '
                                              'state.writers.is_ready())?',
                                              'mod alias_reader_claim;',
                                              'held.exclusion_source != source || held.exclusion_alias != '
                                              'alias',
                                              'state.readers.request_alias(origin, alias, '
                                              'held.claim.scope.clone(), exemption, true, true,)',
                                              'held.exclusion_alias = alias'],
 'crates/mako-storage-masstree/src/lib.rs': ['impl api::ParticipantBackend for Participant',
                                             'self.0.prepared_rows(',
                                             'self.0.validate()',
                                             'self.0.install(',
                                             'self.0.capture_read_view()',
                                             'self.0.check_read_view()',
                                             'self.0.seal_read_view()',
                                             'self.0.export_read_view()',
                                             'impl api::OwnedReadViewBackend for View'],
 'crates/mako-storage-rocksdb/src/lane.rs': ['self.active()?.read_view_facts()', 'api::ReadViewCheck {'],
 'crates/mako-storage-rocksdb/src/read_view.rs': ['self.view.read_view_facts()', 'api::ReadViewCheck {'],
 'crates/raft-host/src/durable.rs': ['self.log.journal.persist(raw)?'],
 'crates/raft-host/src/local.rs': ['disk.journal.persist(',
                                   'ProposalStatus::Applied',
                                   'self.0.machine.apply(',
                                   'raft_core::retention::may_trim('],
 'crates/sto-core/src/protocol/admission.rs': ['core::admit(',
                                               'core::claim(',
                                               'core::completed(',
                                               'self.last.as_ref() == Some(request) && '
                                               'self.response.is_some()'],
 'crates/sto-core/src/protocol/catalog_view.rs': ['ExcludeReaders { source: Option<super::read_lease::Id> }',
                                                  'source.is_none_or(|id| id.incarnation != 0 && id.serial '
                                                  '!= 0)',
                                                  'ReaderExclusion(super::reader_exclusion::Admission)',
                                                  'ExcludeConnections { source: Option<ConnectionLeaseId> }',
                                                  'Self::ExcludeConnections { source } => '
                                                  'source.is_none_or(|id| id.incarnation != 0 && id.serial '
                                                  '!= 0)'],
 'crates/sto-core/src/protocol/commit.rs': ['driver::coordinate(&mut adapter, count)',
                                            'impl<E: Effects> driver::Effects for Adapter',
                                            'self.effects.lock(',
                                            'self.effects.register()',
                                            'self.effects.prepare(',
                                            'self.effects.decide(',
                                            'self.effects.complete(',
                                            'self.effects.abort_unprepared('],
 'crates/sto-core/src/protocol/journal.rs': ['mod participant_codec;',
                                             '#[serde(with = "participant_codec")]',
                                             'Record::PrepareWriter { rows, .. }',
                                             'Record::PrepareExclusive { rows, .. }',
                                             'p.reader_exclusion == record.excludes_readers()',
                                             'p.reader_exclusion == record.excludes_readers()',
                                             'reader_exclusion: record.excludes_readers()',
                                             'reader_exclusion: false',
                                             'writer.mode != '
                                             'crate::protocol::write_reservations::Mode::Reserved',
                                             'p.writer.as_ref() == record.writer()',
                                             'p.writer.as_ref() == record.writer()',
                                             'writer: record.writer().cloned()',
                                             'writer: None',
                                             'policy::transition(',
                                             'debug_assert_eq!(entry.policy_state(), change.next)',
                                             'Record::PrepareConnectionExclusive { rows, .. }',
                                             'p.connection_exclusion == record.excludes_connections()',
                                             'p.connection_exclusion == record.excludes_connections()',
                                             'connection_exclusion: record.excludes_connections()',
                                             'connection_exclusion: false',
                                             '!participant_codec::valid(p)',
                                             'policy::transition(',
                                             'p.rows.as_deref() == Some(rows) && p.receipt.as_ref() == '
                                             'record.receipt()',
                                             'if change.publish {',
                                             'debug_assert_eq!(entry.policy_state(), change.next)'],
 'crates/sto-core/src/protocol/journal/participant_codec.rs': ['serializer.serialize_tuple(1)?',
                                                               'tuple.serialize_element(&0u8)?',
                                                               'if p.connection_exclusion { 4u8 } else if '
                                                               'p.reader_exclusion { 3u8 } else if '
                                                               'p.writer.is_some() { 2u8 } else { 1u8 }',
                                                               'tuple.serialize_element(writer)?',
                                                               'p.rows.is_none() || p.receipt.is_some()',
                                                               'deserializer.deserialize_tuple(3, Decode)',
                                                               '0 => Ok(None)',
                                                               'connection_exclusion: tag == 4',
                                                               '(!p.connection_exclusion || '
                                                               'p.reader_exclusion)',
                                                               '!valid(&participant)',
                                                               'p.writer.is_none() || (p.rows.is_some() && '
                                                               'p.receipt.is_none())',
                                                               'writer.mode == '
                                                               'crate::protocol::write_reservations::Mode::Reserved',
                                                               'unknown participant tag',
                                                               '1..=5 =>',
                                                               'let writers = if tag == 5',
                                                               'missing catalog writers',
                                                               'if (2..=4).contains(&tag)',
                                                               'reader_exclusion: (3..=4).contains(&tag)',
                                                               'if !valid(&participant)'],
 'crates/sto-core/src/protocol/journal/writers.rs': ['if (connection_exclusion && !reader_exclusion)',
                                                     '(reader_exclusion && claim.mode != Mode::Reserved)'],
 'crates/sto-core/src/protocol/participant.rs': ['crate::protocol::verified::admission::release_protection(',
                                                 'self.session.transaction_id(&request)',
                                                 'self.engine.execute(&request, id,',
                                                 'self.engine.retain_uncertain()'],
 'crates/sto-core/src/protocol/read_lease.rs': ['core::allocate(',
                                                'core::live(',
                                                'core::may_read(',
                                                'core::complete(',
                                                'core::renew(',
                                                'core::may_close(',
                                                'entry.origin != origin',
                                                'now < self.now',
                                                'id.owner != self.owner',
                                                'self.entries.insert('],
 'crates/sto-core/src/protocol/reader_exclusion.rs': ['core::may_exempt(',
                                                      'core::may_request(',
                                                      'core::may_grant(',
                                                      'core::may_prepare(',
                                                      'core::may_release(',
                                                      'allocate(self.next, self.gates.len(), '
                                                      'self.gate_capacity)',
                                                      'source.id == self.reader_id(**serial)',
                                                      'gate.source != source',
                                                      'if !self.readers.is_empty()',
                                                      'reader.origin != origin',
                                                      'gate.origin != origin',
                                                      'id.owner, id.incarnation, id.serial',
                                                      'self.recovery = Recovery::Failed',
                                                      'Recovery::Loading',
                                                      'pub fn begin_recovery(',
                                                      'core::is_foreign_alias_reader(',
                                                      'mod aliases;',
                                                      'mod scopes;',
                                                      'gate.alias != alias',
                                                      'reader.alias.unwrap_or(0)',
                                                      'gate.alias.unwrap_or(0)'],
 'crates/sto-core/src/protocol/reader_exclusion/aliases.rs': ['pub fn acquire_alias_reader(',
                                                              'self.ready(healthy)?',
                                                              'self.validate_origin(origin)?',
                                                              'reader.origin == origin && reader.alias == '
                                                              'Some(alias)',
                                                              'reader.scope != scope',
                                                              'core::blocks_new_alias_reader(',
                                                              'core::may_capture(self.is_ready(), healthy, '
                                                              'blocked)',
                                                              'allocate(self.next, self.readers.len(), '
                                                              'self.reader_capacity)',
                                                              'alias: Some(alias)',
                                                              'pub fn request_alias(',
                                                              'reader.origin == origin && reader.alias == '
                                                              'Some(alias) && reader.scope == scope',
                                                              'self.request_owner(origin, scope, source, '
                                                              'Some(alias), reserved, healthy)'],
 'crates/sto-core/src/protocol/reader_exclusion/scopes.rs': ['core::blocks_new_alias_reader(overlap(&gate.scope, '
                                                             'scope), gate.origin == origin, 0, '
                                                             'gate.alias.unwrap_or(0))',
                                                             'core::may_capture(self.is_ready(), healthy, '
                                                             'blocked)',
                                                             'allocate(next, count, self.reader_capacity)',
                                                             'self.next = next',
                                                             'if reader.newly_acquired'],
 'crates/sto-core/src/protocol/remote.rs': ['pub fn capture_scoped_read_view(',
                                            'Action::CaptureScopedReadView { owner, scope: scope.clone() }',
                                            'Round::new(',
                                            'round.record_capture(',
                                            'round.begin_validation()',
                                            'round.record_check(',
                                            'round.ready()',
                                            'self.call(owner, ReadViewAction::CheckSuccessor, timeout)',
                                            'check.is_successor(own_mutations)',
                                            'check.captured_epoch != check.current_epoch',
                                            'pub fn read_view_admission(',
                                            'Admission::SnapshotChanged',
                                            'Admission::WriterBusy',
                                            'owners != self.owners()',
                                            'pub fn exclude_readers(',
                                            'sources.keys().copied().collect::<Vec<_>>() != owners',
                                            'id.owner != owner || id.incarnation == 0 || id.serial == 0',
                                            'Value::ReaderExclusion(reply)',
                                            'Admission::Capacity => admission = Admission::Capacity',
                                            'Admission::Pending if admission != Admission::Capacity',
                                            'pub fn source_leases(',
                                            'pub fn exclude_catalog_alias_readers(',
                                            'operation: '
                                            'crate::protocol::catalog_view::Operation::ExcludeReaders',
                                            'Value::CatalogView { view: actual, reply: '
                                            'crate::protocol::catalog_view::Reply::ReaderExclusion(reply) } '
                                            'if actual == *view'],
 'crates/sto-core/src/protocol/remote_connection.rs': ['owners != self.owners()',
                                                       'self.call(owner, Action::ExportConnectionLease { '
                                                       'owner })?',
                                                       'id.owner != owner || id.incarnation == 0 || '
                                                       'id.serial == 0',
                                                       'Reply::ConnectionLease(reply) if reply.id == *id',
                                                       'ConnectionLeaseAction::Close',
                                                       'sources.keys().copied().collect::<Vec<_>>() != '
                                                       'owners',
                                                       'Value::ConnectionExclusion(reply)',
                                                       'Action::ExcludeConnections',
                                                       'Admission::Capacity => admission = '
                                                       'Admission::Capacity',
                                                       'Admission::Pending if admission != '
                                                       'Admission::Capacity',
                                                       'self.peers.keys().copied().collect::<Vec<_>>() != '
                                                       'owners',
                                                       'Operation::ExportConnection',
                                                       'Operation::ExcludeConnections',
                                                       'Value::CatalogView { view: actual, reply: '
                                                       'Reply::ConnectionExported(id) } if actual == *view',
                                                       'Value::CatalogView { view: actual, reply: '
                                                       'Reply::ConnectionExclusion(reply) } if actual == '
                                                       '*view'],
 'crates/sto-core/src/protocol/wire.rs': ['read_view::same_view(',
                                          'read_view::same_successor(',
                                          'AcquireWriter {',
                                          'CancelWriter {',
                                          'WriterClaim(',
                                          'ExcludeReaders {',
                                          'ReaderExclusion(',
                                          'source.is_none_or(|source| source.owner == *owner && '
                                          'source.incarnation != 0 && source.serial != 0)',
                                          'pub const VERSION: u32 = 6',
                                          'ExcludeConnections {',
                                          'ConnectionExclusion(',
                                          'super::catalog_view::Operation::ExcludeConnections { source } => '
                                          'source.is_none_or(|id| id.owner == *owner)'],
 'crates/sto-core/src/protocol/write_reservations.rs': ['core::overlaps(',
                                                        'core::compatible(',
                                                        'core::stronger(',
                                                        'core::may_change(',
                                                        'core::may_promote(',
                                                        'core::may_confirm_promotion(',
                                                        'core::may_revert_promotion(',
                                                        'core::promotion_is_final(',
                                                        'allocate(self.next, self.entries.len() - 1, '
                                                        'self.capacity)',
                                                        'self.entries.remove(&id.serial)',
                                                        'entry.promotion = Promotion::Pending',
                                                        'entry.promotion = Promotion::Confirmed',
                                                        'entry.promotion = Promotion::Reverted',
                                                        'core::prepare(',
                                                        'core::renew(',
                                                        'core::uncertain(',
                                                        'core::may_cancel(',
                                                        'core::may_expire(',
                                                        'core::may_finish(',
                                                        'allocate(self.next, self.entries.len(), '
                                                        'self.capacity)',
                                                        'Recovery::Loading',
                                                        'pub fn begin_recovery(',
                                                        'entry.lease.phase != Phase::Active',
                                                        'self.recovery = Recovery::Failed',
                                                        'if !self.is_ready()',
                                                        'entry.origin != origin',
                                                        'id.owner != self.owner',
                                                        'self.entries.insert(',
                                                        'pub fn check_reserved(',
                                                        'entry.scope != *scope',
                                                        'entry.mode != Mode::Reserved',
                                                        '!core::promotion_is_final(entry.promotion)',
                                                        '!core::may_change(entry.lease, id.incarnation, '
                                                        'id.serial, now, healthy)'],
 'crates/sto-masstree-api/src/native.rs': ['self.worker.phase(ParticipantPhase::Collecting)',
                                           'p.lock_writes()',
                                           'p.validate()',
                                           'p.install(time)',
                                           'self.worker.phase(ParticipantPhase::Validated)',
                                           'self.worker.protocol.uncertain = true',
                                           'p.has_writes()',
                                           'p.is_empty()',
                                           'self.worker.database.view_facts(&cut)',
                                           'self.worker.protocol.sealed = Some(ParticipantPhase::Collecting)',
                                           'p.finish(commit && !sealed)',
                                           't.inner.get_at(txn, w, key, cut)'],
 'crates/sto-masstree-api/src/native/read_view.rs': ['self.database.view_facts(&self.cut)',
                                                     'cut.facts()',
                                                     'table.belongs_to(&self.database)',
                                                     'self.check_lifetime()',
                                                     'mpsc::sync_channel::<Work>(128)',
                                                     'runtime.attach()',
                                                     'thread.join()',
                                                     'snapshot_get(worker, &key, &cut)',
                                                     '.snapshot_scan('],
 'crates/sto-masstree/src/lib.rs': ['impl TObject for Adapter',
                                    'cx.try_lock(',
                                    'self.check_native(',
                                    '.install(',
                                    'fn intents(',
                                    'txn.visit_items('],
 'crates/sto-masstree/src/rows.rs': ['mako_rows_abi()',
                                     'mako_rows_lookup_read(',
                                     'mako_rows_lookup_copy(',
                                     'mako_row_read(',
                                     'mako_row_lock(',
                                     'mako_write_prepare(',
                                     'mako_row_install(',
                                     'mako_row_unlock(',
                                     'mako_row_read_at(',
                                     '.start_install()',
                                     '.finish(result.is_ok() && disposition != 2)',
                                     'publication.finish(false)',
                                     'cut.check(self.store.arc())',
                                     'self.0.budget.row_writer_for(owner, self.0.identity, row.key())?',
                                     '.writer_for_owner(table, key, id)',
                                     'let mut publication = self.writer_for(owner)?',
                                     'self.store.arc().budget.row_writer_for(owner, '
                                     'self.store.arc().identity, self.key())?'],
 'crates/sto-masstree/src/rows/snapshots.rs': ['state: Mutex<State>',
                                               'lane.installers.load(Ordering::SeqCst) != 0',
                                               'state.pins.len() >= MAX_VIEWS',
                                               'self.clock.retain_from(*state.pins.values().min().unwrap())',
                                               'state.next_view.checked_add(1)',
                                               'created <= self.catalog',
                                               'self.registry.clock.publication()',
                                               'self.lane.gate.fence()',
                                               'self.lane.writers.fetch_sub(1, Ordering::SeqCst)',
                                               'self.release()',
                                               'compare_exchange(0, CAPTURING, Ordering::SeqCst, '
                                               'Ordering::SeqCst)',
                                               'increment(&self.lane.installers)?',
                                               'self.lane.gate.0.load(Ordering::SeqCst)',
                                               'self.lane.installers.fetch_sub(1, Ordering::SeqCst)',
                                               'fetch_update(Ordering::SeqCst, Ordering::SeqCst, |old| '
                                               'old.checked_add(1))'],
 'crates/sto-rocksdb/src/checkpoint.rs': ['rocks.checkpoint(',
                                          'sync_tree(',
                                          'crate::directory::publish(',
                                          'file.sync_all()',
                                          'fs::rename('],
 'crates/sto-rocksdb/src/directory.rs': ['file.sync_all()', 'fs::rename(', 'publish_link('],
 'crates/sto-rocksdb/src/read_view.rs': ['self.db.ensure_distributed()',
                                         'self.check_lifetime()',
                                         'self.db.range.writer_reservations()',
                                         'self.db.range.generation.load(Ordering::Acquire)',
                                         'self.db.epoch.load(Ordering::Acquire)'],
 'crates/sto-rocksdb/src/transaction.rs': ['range.reservations.load(Ordering::Acquire)',
                                           'range.generation.load(Ordering::Acquire)',
                                           'epoch.load(Ordering::Acquire)',
                                           'retained.has_writes()',
                                           'self.check_read_view_lifetime()'],
 'src/cluster/manager.rs': ['CoordinatorState::from_metadata(',
                            'self.metadata_gate()?',
                            'Operation::Receive',
                            'Request::Finish',
                            'wire::PUBLISH',
                            'self.host.can_migrate('],
 'src/cluster/runtime.rs': ['self.host.acquire_range(plan)',
                            'self.host.reset_ranges()',
                            'guard.drained()',
                            'guard.finish()'],
 'src/mako/storage/mtree_rows.cc': ['mako_row_read(',
                                    'mako_row_check(',
                                    'mako_row_lock(',
                                    'mako_write_prepare(',
                                    'mako_row_install(',
                                    'mako_row_unlock(',
                                    'mako_row_read_at(',
                                    'mako_row_budget_retain_from(',
                                    'publication.compare_exchange_weak(publication, publication + 1)',
                                    'w->publication = r->publication',
                                    'w->version = state >> 16',
                                    'snapshot_floor == UINT64_MAX',
                                    'node->publication <= snapshot_floor'],
 'crates/mako-rocksdb/src/lib.rs': ['self.db.check_admission(session)?',
                                    'self.db.check_admission(&**session).err()',
                                    'check(session.authority())'],
 'crates/mako-rocksdb/src/snapshot.rs': ['self.check_admission(&*session)', 'session.rollback()'],
 'crates/sto-core/src/protocol/epoch.rs': ['Epochs::new(1)',
                                           'state.enter()',
                                           '.cut()',
                                           '.drained(cut)',
                                           'state.release(self.epoch)'],
 'crates/sto-core/src/protocol/range_lock.rs': ['policy::ordinary_access(',
                                                'policy::current(',
                                                'policy::enter_io(',
                                                'policy::exit_io(',
                                                'policy::finishable(',
                                                'policy::reset('],
 'crates/sto-rocksdb/src/history.rs': ['crate::history_core::compatible_version(',
                                       'crate::history_core::at_or_before(',
                                       'snapshot.scan(&start, Some(&end), true, 1,',
                                       'encoded_key != key(table, raw, time.timestamp())'],
 'crates/sto-rocksdb/src/distributed.rs': ['crate::history::stage(',
                                           'crate::history_core::install(',
                                           'crate::history_core::Install::HistoryOnly => continue',
                                           'shadow.insert(']}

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
    expected = {'admission','catalog_view','commit','contracts','epoch','journal','participant','range_lock','read_lease','reader_exclusion','redo','remote','scope_set','wire','write_reservations','verified'}
    stripped = parent.replace('#![forbid(unsafe_code)]','')
    stripped = stripped.replace('#[allow(clippy::too_many_arguments)]\npub mod verified;', 'pub mod verified;')
    if set(re.findall(r'pub mod (\w+);',stripped)) != expected or re.sub(r'pub mod \w+;', '', stripped).strip():
        raise SystemExit('STO protocol module declarations changed')
    if 'mod coordinator' in parent or 'legacy_coordinator' in root:
        raise SystemExit('Historical coordinator reentered production')


def audit():
    audit_configuration()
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
    ('journal repeats committed effects', 'journal.rs', 'publish = matches!(d, Decision::Commit) && matches!(s.outcome, Decision::Pending);', 'publish = matches!(d, Decision::Commit);', 'journal', 'transition'),
    ('journal accepts changed prepared intent', 'journal.rs', 'if !exact_intent || matches!(s.outcome, Decision::Abort)', 'if matches!(s.outcome, Decision::Abort)', 'journal', 'transition'),
    ('journal overwrites a saved decision', 'journal.rs', '|| !agrees(s.decision, d) || !agrees(s.outcome, d) { return None; }', '|| !agrees(s.outcome, d) { return None; }', 'journal', 'transition'),
    ('journal rejects all valid operations', 'journal.rs', 'if !valid(s) { return None; }', 'if true { return None; }', 'journal', 'transition'),
    ('journal completes before coordinator decision', 'journal.rs', 'matches!(d, Decision::Pending) || (coordinator && !same_decision(s.decision, d))', 'matches!(d, Decision::Pending)', 'journal', 'transition'),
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

def controls(run_proof, workers=1):
    def run_control(control):
        name, filename, before, after, module, function = control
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
     'if new.0 == old.0 && new.1 == old.1 && new.2 == old.2 && !exact_payload {',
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
