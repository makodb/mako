//! Committed membership extension. Policy is executable Verus; the separate
//! component proof connects these transitions to the pinned dynamic Raft model.
use super::*;
use crate::membership_core as policy;

pub(super) fn membership_at(
    disk: &Disk,
    image: Option<&Image>,
    index: u64,
) -> std::io::Result<Membership> {
    if index < disk.state.snap_index || index > disk.state.hard.commit {
        return Err(crate::inspection::invalid(
            "membership cut outside retained committed history",
        ));
    }
    let mut membership = match image {
        Some(image) => image.read_membership(&image.manifest_checked()?)?,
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
            membership
                .successor(next, position)
                .map_err(crate::inspection::invalid)?;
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
        self.catch_up = catchup::CatchUp::default();
        self.peer_errors.retain(|id, _| self.membership.peers().any(|p| p.id == *id));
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
                    needs_image: false,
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
            let pending = (self.core.commit_index_ + 1..=self.core.raft_log_.last_index()).any(|index| {
                self.core.raft_log_.get(index).is_some_and(|e| matches!(e.cmd(), Command::Membership(_)))
            });
            // The event loop supplies one stable observation. Descriptor checks
            // below preserve their existing priority over learner readiness.
            match policy::admit(policy::Admission {
                healthy: self.failure.is_none(), maintenance: self.maintenance,
                leader: self.core.is_leader_, current: self.core.current_term_, requested: term,
                committed_term: self.position(self.core.commit_index_).term, pending,
                promote: false, learner_term: 0, matched: 0, last: self.core.raft_log_.last_index(),
            }) {
                Some(policy::Refusal::Unavailable) => return Err(AdmissionError::Unavailable("host unavailable".into())),
                Some(policy::Refusal::NotLeader) => return Err(AdmissionError::NotLeader {
                    term: self.core.current_term_,
                    leader: (self.core.current_leader_id_ != u16::MAX).then_some(self.core.current_leader_id_),
                }),
                Some(policy::Refusal::Pending) => return Err(AdmissionError::MembershipPending),
                Some(policy::Refusal::LearnerBehind) => return Err(AdmissionError::LearnerNotCaughtUp),
                None => (),
            }
            let next = self
                .membership
                .change(self.core.raft_log_.last_index() + 1, &change)
                .map_err(AdmissionError::InvalidMembership)?;
            if let MembershipChange::Promote(id) = &change {
                let caught_up = self.learners.get(id).is_some_and(|p| {
                    policy::learner_ready(term, p.term, p.matched, self.core.raft_log_.last_index())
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
        match policy::install(self.membership.index, next.index, next == self.membership) {
            policy::Install::Replay => return Ok(()),
            policy::Install::Reject => return Err("membership regressed or conflicts at the same index".into()),
            policy::Install::Apply => (),
        }
        // Give outgoing peers the committed decision before retiring their
        // connections, including when this leader removes itself.
        if let Some(notice) = raft_core::send_capture::notice(&self.core) {
            let previous = Position { index: notice.previous, term: notice.previous_term };
            let old_peers = self.peers.keys().copied().collect::<Vec<_>>();
            for peer in old_peers {
                self.send(
                    peer,
                    Job::Rpc {
                        request: Request::Append {
                            term: notice.term,
                            previous,
                            fingerprint: self.disk.cumulative_fingerprint(previous),
                            commit: notice.commit,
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
        let progress = progress.into_iter().map(|(site, (next, matched))| {
            raft_core::membership::MemberProgress { site, next, matched }
        }).collect::<Vec<_>>();
        self.core.install_voters(next.voters.iter().map(|p| p.id).collect(), &progress);
        for read in &mut self.reads {
            read.applied_through = None;
            read.minimum_round = self.core.heartbeat_round_;
        }
        self.campaign = None;
        self.membership = next;
        self.refresh_transports();
        self.reset_timer();
        self.last_tick = Instant::now() - self.cfg.heartbeat_interval;
        Ok(())
    }

    pub(super) fn learner_needs_checkpoint(&self) -> bool {
        self.core.is_leader_
            && self.image.as_ref().is_none_or(|image|
                image.reference.position.index < self.membership.index)
            && self.learners.iter().any(|(&peer, p)| peer != self.cfg.node && p.needs_image)
    }

    pub(super) fn replicate_learners(&mut self) {
        let needs_checkpoint = self.learner_needs_checkpoint();
        let term = self.core.current_term_;
        let last = self.core.raft_log_.last_index();
        let mut jobs = Vec::new();
        let mut capture = false;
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
            if progress.needs_image && needs_checkpoint {
                // An empty learner must see its committed add in the image.
                // Coalesce simultaneous joins, and let application reach that
                // cut before scheduling capture. An offline peer cannot force it.
                capture = true;
                continue;
            }
            if !progress.needs_image && next < self.core.raft_log_.base() {
                if let Some((request, end)) = self.catch_up.append(peer, term, progress.matched) {
                    progress.inflight = true;
                    jobs.push((peer, Job::Rpc {
                        request, tag: Tag::LearnerAppend { peer, term, end },
                    }));
                    continue;
                }
            }
            if progress.needs_image || next < self.core.raft_log_.base() {
                if let Some(image) = self.image.clone() {
                    progress.inflight = true;
                    jobs.push((
                        peer,
                        Job::Snapshot {
                            tag: Tag::LearnerSnapshot {
                                peer,
                                term,
                                position: image.reference.position,
                            },
                            offer: transport::SnapshotOffer {
                                term,
                                fingerprint: self.disk.cumulative_fingerprint(image.reference.position),
                                image,
                            },
                        },
                    ));
                }
                continue;
            }
            let Some(batch) = raft_core::send_capture::capture(
                &self.core, next, 64, self.cfg.max_command_bytes as u64,
            ) else {
                continue;
            };
            let end = batch.previous + batch.entries.len() as u64;
            let previous = Position { index: batch.previous, term: batch.previous_term };
            progress.inflight = true;
            jobs.push((
                peer,
                Job::Rpc {
                    request: Request::Append {
                        term: batch.term,
                        previous,
                        fingerprint: self.disk.cumulative_fingerprint(previous),
                        commit: batch.commit,
                        batch: Batch(batch.entries),
                    },
                    tag: Tag::LearnerAppend { peer, term, end },
                },
            ));
        }
        if capture && Instant::now() >= self.retry_at
            && self.applied.index >= self.membership.index && self.retirement_available()
            && !self.creating && !self.maintenance && !self.paused() && self.checkpoint_waiter.is_none()
        {
            // The same path as an explicit checkpoint, including the fatal
            // error and crash contracts. No caller is waiting on this reply.
            self.checkpoint_waiter = Some(mpsc::sync_channel(1).0);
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
        if matches!(result, Ok(Response::NeedsSnapshot)) {
            self.catch_up.finish(peer);
            progress.needs_image = true;
            progress.matched = 0;
            return;
        }
        let (reply_term, accepted) = match result {
            Ok(Response::Append { term: reply_term, accepted, .. }) if !snapshot => (reply_term, accepted),
            Ok(Response::Snapshot { term: reply_term, accepted }) if snapshot => (reply_term, accepted),
            Ok(Response::SnapshotCurrent { term: reply_term }) if snapshot => (reply_term, true),
            _ => (term, false),
        };
        if policy::learner_reply(self.core.is_leader_, term, self.core.current_term_,
            reply_term, accepted, end, self.core.raft_log_.last_index()) {
            progress.needs_image = false;
            progress.matched = progress.matched.max(end);
            progress.next = progress.matched + 1;
            self.catch_up.matched(peer, end, self.core.commit_index_);
        } else {
            self.catch_up.finish(peer);
            if !snapshot {
                progress.next = (progress.next / 2).max(1);
            }
        }
        if progress.matched < self.core.raft_log_.last_index() {
            self.last_tick = Instant::now() - self.cfg.heartbeat_interval;
        }
    }
}
