//! Membership is a host protocol extension. The core's fixed-configuration
//! Verus refinement does not cover these transitions.
use super::*;

pub(super) fn membership_at(
    disk: &Disk,
    image: Option<&Image>,
    index: u64,
) -> Result<Membership, String> {
    if index < disk.state.snap_index || index > disk.state.hard.commit {
        return Err("membership cut outside retained committed history".into());
    }
    let mut membership = match image {
        Some(image) => image.membership(&disk.bootstrap)?,
        None => disk.bootstrap.clone(),
    };
    for (offset, (term, command)) in disk.state.entries.iter().enumerate() {
        let position = Position {
            index: disk.state.snap_index + offset as u64 + 1,
            term: *term,
        };
        if position.index > index {
            break;
        }
        if let Command::Membership(next) = command {
            membership.successor(next, position)?;
            membership = next.clone();
        }
    }
    Ok(membership)
}

impl Group {
    pub(super) fn refresh_transports(&mut self) {
        // Each worker tags replies with the configuration that launched it.
        // Clearing queues retires old workers without blocking the event loop.
        self.peers.clear();
        self.snapshot_peers.clear();
        self.snapshot_sending.clear();
        self.learners
            .retain(|id, _| self.membership.learners.iter().any(|p| p.id == *id));
        for peer in self.membership.peers().filter(|p| p.id != self.cfg.node) {
            for snapshot in [false, true] {
                let (sender, thread) = transport::peer_thread(
                    self.cfg.clone(),
                    peer.clone(),
                    self.events.clone(),
                    self.poll.clone(),
                    self.isolation.clone(),
                    self.membership.index,
                );
                if snapshot {
                    self.snapshot_peers.insert(peer.id, sender);
                } else {
                    self.peers.insert(peer.id, sender);
                }
                self.peer_threads.push(thread);
            }
        }
        for peer in &self.membership.learners {
            self.learners
                .entry(peer.id)
                .or_insert(LearnerProgress {
                    next: self.core.raft_log_.last_index() + 1,
                    matched: 0,
                    term: 0,
                    inflight: false,
                })
                .inflight = false;
        }
        // Reap finished workers so repeated changes do not retain thread handles.
        let mut slot = 0;
        while slot < self.peer_threads.len() {
            if self.peer_threads[slot].is_finished() {
                let _ = self.peer_threads.swap_remove(slot).join();
            } else {
                slot += 1;
            }
        }
    }

    pub(super) fn admit_membership(
        &mut self,
        term: u64,
        change: MembershipChange,
        reply: AdmissionReply,
    ) -> Result<(), String> {
        let result = (|| {
            if self.failure.is_some() || self.maintenance {
                return Err(AdmissionError::Unavailable("host unavailable".into()));
            }
            if !self.core.is_leader_ || self.core.current_term_ != term {
                return Err(AdmissionError::NotLeader {
                    term: self.core.current_term_,
                    leader: (self.core.current_leader_id_ != u16::MAX)
                        .then_some(self.core.current_leader_id_),
                });
            }
            // Commit the new leader's no-op before making another change. This
            // closes any configuration inherited from a previous leader.
            if self.position(self.core.commit_index_).term != term {
                return Err(AdmissionError::MembershipPending);
            }
            for index in self.core.commit_index_ + 1..=self.core.raft_log_.last_index() {
                if self
                    .core
                    .raft_log_
                    .get(index)
                    .is_some_and(|e| matches!(e.cmd(), Command::Membership(_)))
                {
                    return Err(AdmissionError::MembershipPending);
                }
            }
            let next = self
                .membership
                .change(self.core.raft_log_.last_index() + 1, &change)
                .map_err(AdmissionError::InvalidMembership)?;
            if let MembershipChange::Promote(id) = &change {
                let caught_up = self.learners.get(id).is_some_and(|p| {
                    p.term == term && p.matched >= self.core.raft_log_.last_index()
                });
                if !caught_up {
                    return Err(AdmissionError::LearnerNotCaughtUp);
                }
            }
            Ok(next)
        })();
        match result {
            Ok(next) => self.handle(Message::Propose {
                _bytes: None,
                term,
                command: Command::Membership(next),
                reply,
            }),
            Err(error) => {
                let _ = reply.send(Err(error));
                Ok(())
            }
        }
    }

    pub(super) fn apply_committed_membership(&mut self) -> Result<(), String> {
        let first = (self.membership_scanned + 1).max(self.core.raft_log_.base());
        let mut changes = Vec::new();
        for index in first..=self.core.commit_index_ {
            if let Some(entry) = self.core.raft_log_.get(index) {
                if let Command::Membership(next) = entry.cmd() {
                    changes.push((self.position(index), next.clone()));
                }
            }
        }
        self.membership_scanned = self.core.commit_index_;
        for (position, next) in changes {
            self.membership.successor(&next, position)?;
            self.install_membership(next)?;
        }
        Ok(())
    }

    pub(super) fn install_membership(&mut self, next: Membership) -> Result<(), String> {
        next.validate()?;
        if next.index < self.membership.index {
            return Err("membership regressed".into());
        }
        if next == self.membership {
            return Ok(());
        }
        if next.index == self.membership.index {
            return Err("conflicting membership at the same index".into());
        }
        // Give outgoing peers the committed decision before retiring their
        // connections, including when this leader removes itself.
        if self.core.is_leader_ {
            let previous = self.position(self.core.commit_index_);
            let old_peers = self.peers.keys().copied().collect::<Vec<_>>();
            for peer in old_peers {
                self.send(
                    peer,
                    Job::Rpc {
                        request: Request::Append {
                            term: self.core.current_term_,
                            previous,
                            commit: previous.index,
                            batch: Batch(Vec::new()),
                        },
                        tag: Tag::Retired,
                    },
                );
            }
        }
        let mut progress = BTreeMap::new();
        for ordinal in 0..self.core.peers_.len() {
            progress.insert(
                self.core.peer_site_at(ordinal),
                (
                    self.core.peers_.next_index(ordinal),
                    self.core.peers_.match_index(ordinal),
                ),
            );
        }
        for (peer, p) in &self.learners {
            if p.term == self.core.current_term_ {
                progress.insert(*peer, (p.next, p.matched));
            }
        }
        // Preserve term, durable vote, log and commit. This is the sole runtime
        // write to the core's configuration. Replication and election quorums
        // use the new voter-only table; learners never enter it.
        self.core.reset_round_state();
        self.core.config_members_ = next.voters.iter().map(|p| p.id).collect();
        self.core.gated_ = next.is_voter(self.cfg.node);
        self.core
            .rebuild_peer_tables(self.core.raft_log_.last_index() + 1);
        for ordinal in 0..self.core.peers_.len() {
            if let Some((next_index, matched)) = progress.get(&self.core.peer_site_at(ordinal)) {
                self.core
                    .peers_
                    .accept_through(ordinal, *matched, true, *next_index);
                self.core.peers_.set_next_index(ordinal, *next_index);
            }
        }
        self.core.read_quorum_confirmed_term_ = 0;
        self.core.read_quorum_confirmed_round_ = 0;
        for read in &mut self.reads {
            read.applied_through = None;
            read.minimum_round = self.core.heartbeat_round_;
        }
        self.campaign = None;
        self.core.req_voting_ = false;
        self.core.election_in_progress_ = false;
        if !next.is_voter(self.cfg.node) {
            self.core.is_leader_ = false;
        }
        if !next.is_voter(self.core.current_leader_id_) {
            self.core.current_leader_id_ = u16::MAX;
        }
        self.membership = next;
        self.refresh_transports();
        self.reset_timer();
        self.last_tick = Instant::now() - self.cfg.heartbeat_interval;
        Ok(())
    }

    pub(super) fn replicate_learners(&mut self) {
        let term = self.core.current_term_;
        let last = self.core.raft_log_.last_index();
        let mut jobs = Vec::new();
        for (&peer, progress) in &mut self.learners {
            if peer == self.cfg.node {
                continue;
            }
            if progress.term != term {
                progress.term = term;
                progress.next = last + 1;
                progress.matched = 0;
                progress.inflight = false;
            }
            if progress.inflight {
                continue;
            }
            let next = progress.next.min(last + 1);
            if next < self.core.raft_log_.base() {
                if let Some(image) = self.image.clone() {
                    progress.inflight = true;
                    jobs.push((
                        peer,
                        Job::Snapshot {
                            term,
                            tag: Tag::LearnerSnapshot {
                                peer,
                                term,
                                position: image.reference.position,
                            },
                            image,
                        },
                    ));
                }
                continue;
            }
            let previous_index = next - 1;
            let previous_term = if previous_index == self.core.snapidx_ {
                self.core.snapterm_ as u64
            } else {
                self.core
                    .raft_log_
                    .get(previous_index)
                    .map_or(0, |e| e.term() as u64)
            };
            let mut entries = Vec::new();
            let mut size = 0;
            for index in next..=last {
                let Some(entry) = self.core.raft_log_.get(index) else {
                    break;
                };
                if !entries.is_empty()
                    && size + entry.cmd().size() > self.cfg.max_command_bytes as u64
                {
                    break;
                }
                size += entry.cmd().size();
                entries.push((entry.term() as u64, entry.cmd().clone()));
                if entries.len() >= 64 {
                    break;
                }
            }
            let end = previous_index + entries.len() as u64;
            progress.inflight = true;
            jobs.push((
                peer,
                Job::Rpc {
                    request: Request::Append {
                        term,
                        previous: Position {
                            index: previous_index,
                            term: previous_term,
                        },
                        commit: self.core.commit_index_,
                        batch: Batch(entries),
                    },
                    tag: Tag::LearnerAppend { peer, term, end },
                },
            ));
        }
        for (peer, job) in jobs {
            self.send(peer, job);
        }
    }

    pub(super) fn learner_reply(
        &mut self,
        peer: u16,
        term: u64,
        end: u64,
        result: Result<Response, String>,
        snapshot: bool,
    ) {
        let Some(progress) = self.learners.get_mut(&peer) else {
            return;
        };
        if progress.term != term || self.core.current_term_ != term || !self.core.is_leader_ {
            return;
        }
        progress.inflight = false;
        let accepted = match result {
            Ok(Response::Append {
                term: reply_term,
                accepted,
                ..
            }) if !snapshot => accepted && reply_term == term,
            Ok(Response::Snapshot {
                term: reply_term,
                accepted,
            }) if snapshot => accepted && reply_term == term,
            Ok(Response::SnapshotCurrent { term: reply_term }) if snapshot => reply_term == term,
            _ => false,
        };
        if accepted && end <= self.core.raft_log_.last_index() {
            progress.matched = progress.matched.max(end);
            progress.next = progress.matched + 1;
        } else if !snapshot {
            progress.next = (progress.next / 2).max(1);
        }
        if progress.matched < self.core.raft_log_.last_index() {
            self.last_tick = Instant::now() - self.cfg.heartbeat_interval;
        }
    }
}
