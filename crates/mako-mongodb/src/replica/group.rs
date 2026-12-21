//! Follow the local Raft host. Publishing a writable MongoDB primary requires
//! both a current-term quorum barrier and a durable application election.
use super::*;

#[derive(Default)]
pub(super) struct Progress {
    pub(super) leader: Option<u16>,
    applied: Option<u64>,
    checked: Option<Instant>,
}

impl Node {
    #[cfg(target_os = "linux")]
    pub(crate) fn output_primary(&self) -> Result<(SocketAddr, i64)> {
        let state = self.lock()?;
        let peers = self.peers.as_ref().ok_or_else(invalid_state)?;
        let stopped = || Error::new(189, "PrimarySteppedDown", "No primary exists currently");
        // A snapshot can take longer to evaluate than an election. Bind it
        // to the term in which this operation was admitted as a secondary.
        let started = MEMBER.get().filter(|&term| term < 0).ok_or_else(stopped)?;
        if self.signed_term() != started
            || state.member.as_ref().map(|m| i64::from(m.term)) != Some(-started)
        {
            return Err(stopped());
        }
        let leader = state
            .group
            .leader
            .filter(|&id| id != peers.local)
            .ok_or_else(stopped)?;
        let address = peers.client_address(leader).ok_or_else(invalid_state)?;
        Ok((address, -started))
    }

    pub(super) fn local_index(&self) -> usize {
        self.peers.as_ref().map_or(0, |p| p.local as usize)
    }

    pub(crate) fn bootstrap_listener(&self) -> Option<SocketAddr> {
        self.peers
            .as_ref()
            .filter(|p| p.report_bootstrap())
            .map(|_| self.address)
    }

    pub(super) fn voters(&self) -> usize {
        self.peers.as_ref().map_or(1, |p| p.hosts.len())
    }

    fn load_group(&self, store: &Store, worker: &mut Worker) -> Result<Option<Member>> {
        store.read_transaction(worker, |tx| {
            let rows = tx.scan("local", COLLECTION, None, 2)?;
            let at = tx.restore_replica_time()?;
            if rows.is_empty() && at.is_none() {
                return Ok(None);
            }
            if rows.len() != 1 || rows[0].1.get_str("_id") != Ok(self.name.as_str()) {
                return Err(invalid_state());
            }
            let (election, previous) = tx.replica_election()?;
            let member = Member::new(self, rows.into_iter().next().unwrap().1, election, previous)?;
            self.check_host(&member.host, member.version, member.term)?;
            self.restore_defaults(tx)?;
            self.read_limit
                .publish(crate::cluster_parameters::read_limit(tx)?);
            self.committed(at.ok_or_else(invalid_state)?);
            Ok(Some(member))
        })
    }

    fn promote(
        &self,
        store: &Store,
        worker: &mut Worker,
        member: &Member,
        term: i32,
    ) -> Result<Member> {
        let mut config = member.config.clone();
        config.insert("term", term);
        let elected = store.transaction(worker, |tx| {
            tx.internal_write(|tx| {
                let previous = tx.restore_replica_time()?.ok_or_else(invalid_state)?;
                let at = tx.advance_replica_time()?;
                let elected = Member::new(self, config, at, previous)?;
                tx.start_oplog(at, i64::from(term), false, &self.oplog)?;
                tx.record_election(at, previous)?;
                tx.delete("local", COLLECTION, &Bson::String(self.name.clone()))?;
                tx.insert("local", COLLECTION, &elected.config)?;
                Ok(elected)
            })
        })?;
        self.committed(elected.election);
        Ok(elected)
    }

    pub(super) fn sync_group(&self, store: &Store, worker: &mut Worker) -> Result<()> {
        let group = store.group().ok_or_else(invalid_state)?;
        let mut state = self.lock()?;
        if matches!(state.role, Role::SteppingDown) {
            return Ok(());
        }
        let mut status = group.status();
        if let Some(message) = status.failure {
            self.log_term.store(-self.log_term(), Ordering::Release);
            return Err(Error::new(11600, "InterruptedAtShutdown", message));
        }
        if status.is_leader
            && (group.term() != status.term
                || state
                    .group
                    .checked
                    .is_none_or(|last| last.elapsed() >= Duration::from_millis(200)))
        {
            // A read barrier waits for application as well as quorum. Start
            // its timer between local commits, so a large pending write cannot
            // revoke its own confirmed term during the final application.
            store.fence_primary(|| {
                group.confirm(status.term, Duration::from_millis(700));
            })?;
            state.group.checked = Some(Instant::now());
            status = group.status();
        }
        let term = i32::try_from(status.term).map_err(|_| invalid_state())?;
        let primary = term > 0 && status.is_leader && group.term() == status.term;
        let leader = if primary {
            Some(self.local_index() as u16)
        } else {
            status
                .leader
                .filter(|id| usize::from(*id) != self.local_index())
        };
        let lost = self.writable_primary() && (!primary || self.log_term() != i64::from(term));
        if lost {
            store.fence_primary(|| self.log_term.store(-self.log_term(), Ordering::Release))?;
            state.group.checked = None;
        }
        let was = state
            .member
            .as_ref()
            .map(|m| (m.term, m.version, state.role.writable()));
        let reload = state.group.applied.is_none()
            || lost
            || (state.group.applied != Some(status.applied.index) && !self.writable_primary())
            || (primary && !self.writable_primary() && state.member.is_some());
        if reload {
            state.member = self.load_group(store, worker)?.map(Arc::new);
            store.remote_apply();
        }
        state.group.applied = Some(status.applied.index);
        let before = state.group.leader;
        state.group.leader = leader;
        if let Some(member) = state.member.as_ref() {
            if primary && member.term < term {
                state.member = Some(Arc::new(self.promote(store, worker, member, term)?));
            }
            let actual = state.member.as_ref().unwrap().term;
            let writable = primary && term == actual;
            state.role = if writable {
                Role::Primary
            } else if let secondary @ Role::Secondary { .. } = state.role {
                secondary
            } else {
                Role::Secondary {
                    until: Instant::now(),
                    maintenance: 0,
                }
            };
            self.log_term.store(
                if writable {
                    i64::from(actual)
                } else {
                    -i64::from(actual)
                },
                Ordering::Release,
            );
        }
        let now = state
            .member
            .as_ref()
            .map(|m| (m.term, m.version, state.role.writable()));
        if before != leader || was != now {
            state.counter += 1;
            self.changed.notify_all();
        }
        drop(state);
        if lost {
            self.participants.interrupt(|_| true)?;
        }
        Ok(())
    }
}
