//! Committed membership extension. Policy is executable Verus; the separate
//! component proof connects these transitions to the pinned dynamic Raft model.
use super::*;
use crate::membership_core as policy;
use crate::LearnerStatus;
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct LearnerProgress {
    admitted: u64,
    next: u64,
    minimum_snapshot: u64,
    wait_until: Option<Instant>,
    matched: u64,
    matched_bytes: u128,
    term: u64,
    inflight: Option<Transfer>,
    // Lower bound on the time of the answer, measured on the leader.
    confirmed_since: Option<Instant>,
}
struct Transfer {
    snapshot: bool,
    entries: u64,
    deferred: bool,
    // Preserve the cut even if the leader compacts during the RPC.
    bytes: u128,
}

/// Only the leader needs this index, and only while it has learners. Within
/// one leadership term the retained log only grows at the back and compacts
/// at the front. A suffix replacement on a follower invalidates the whole
/// index. The first total belongs to the checkpoint, the last to the tip.
#[derive(Default)]
pub(super) struct LearnerLog {
    term: u64,
    base: u64,
    totals: VecDeque<u128>,
}
impl LearnerLog {
    fn update(&mut self, core: &RaftCore<Command>) -> Result<(), String> {
        if self.term != core.current_term_ || self.totals.is_empty() {
            self.term = core.current_term_;
            self.base = core.snapidx_;
            self.totals = VecDeque::from([0]);
        }
        if self.base < core.snapidx_ {
            self.totals.drain(..(core.snapidx_ - self.base) as usize);
            self.base = core.snapidx_;
        }
        for index in self.base + self.totals.len() as u64..=core.raft_log_.last_index() {
            let entry = core
                .raft_log_
                .get(index)
                .ok_or("missing learner log entry")?;
            // At most u64::MAX entries of at most u64::MAX bytes in any term.
            self.totals
                .push_back(self.totals.back().unwrap() + u128::from(entry.payload_bytes()));
        }
        Ok(())
    }

    fn through(&self, index: u64) -> u128 {
        self.totals[(index - self.base) as usize]
    }
}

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
    fn learner_status(&self, id: u16, p: &LearnerProgress, now: Instant) -> LearnerStatus {
        let current = self.core.current_term_;
        let last = self.core.raft_log_.last_index();
        let matched = if p.term == current { p.matched } else { 0 };
        let bytes = self.learner_log.through(last)
            - if p.term == current {
                p.matched_bytes
            } else {
                0
            };
        let age = p
            .confirmed_since
            .map(|at| now.saturating_duration_since(at));
        let installing_snapshot = p.inflight.as_ref().is_some_and(|t| t.snapshot);
        // The core's execute watermark stays at the frozen cut even as
        // application advances through the suffix on its own worker.
        let compacted = if self.creating {
            self.core.snapidx_.max(self.core.execute_index_)
        } else {
            self.core.snapidx_
        };
        let snapshot_required =
            policy::snapshot_required(compacted, p.next, matched, installing_snapshot);
        let ready = policy::learner_ready(policy::Readiness {
            current,
            captured: p.term,
            reply_age_ns: age.map(|a| a.as_nanos()),
            timeout_ns: self.cfg.election_timeout.as_nanos(),
            compacted,
            next: p.next,
            installing: installing_snapshot,
            admitted: p.admitted,
            matched,
            last,
            bytes,
            max_entries: self.cfg.promotion.max_entries,
            max_bytes: self.cfg.promotion.max_bytes,
        });
        LearnerStatus {
            id,
            matched,
            last,
            entries_behind: last.saturating_sub(matched),
            bytes_behind: bytes,
            offline: p.term != current || age.is_none_or(|a| a >= self.cfg.election_timeout),
            snapshot_required,
            installing_snapshot,
            ready,
        }
    }

    pub(super) fn learner_statuses(&self) -> Vec<LearnerStatus> {
        if !self.core.is_leader_ || self.failure.is_some() || self.maintenance {
            return Vec::new();
        }
        let now = Instant::now();
        self.learners
            .iter()
            .map(|(&id, p)| self.learner_status(id, p, now))
            .collect()
    }

    pub(super) fn refresh_transports(&mut self) -> std::io::Result<()> {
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
                )?;
                if snapshot {
                    self.snapshot_peers.insert(peer.id, sender);
                } else {
                    self.peers.insert(peer.id, sender);
                }
                self.peer_threads.push(thread);
            }
        }
        for peer in &self.membership.learners {
            let progress = self.learners
                .entry(peer.id)
                .or_insert_with(|| LearnerProgress {
                    admitted: self.membership.index,
                    ..Default::default()
                });
            progress.inflight = None;
            progress.wait_until = None;
            if progress.next == 0 && progress.minimum_snapshot != 0 {
                progress.minimum_snapshot = progress.minimum_snapshot.max(self.membership.index);
            }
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
        Ok(())
    }

    pub(super) fn membership_confirmed(&self) -> usize {
        if self.core.is_leader_ {
            1 + self.confirmed.len()
        } else {
            0
        }
    }

    pub(super) fn confirmation_index(&self) -> u64 {
        if self.core.is_leader_ {
            self.membership.index.max(self.confirm_through)
        } else {
            0
        }
    }

    pub(super) fn pending_change(&self) -> Option<&Membership> {
        (self.core.commit_index_ + 1..=self.core.raft_log_.last_index()).find_map(
            |index| match self.core.raft_log_.get(index)?.cmd() {
                Command::Membership(next) => Some(next),
                _ => None,
            },
        )
    }

    /// The uncommitted suffix itself is always above the applied cut. Only a
    /// newly admitted voter can depend on retaining earlier entries. Once it
    /// confirms this cut, even an uncommitted promotion no longer pins it.
    /// A blank replacement cannot use any suffix until it gets an image
    /// covering its admission. Permit that image, never an earlier cut.
    pub(super) fn checkpoint_pinned(&self, cut: u64) -> bool {
        self.pending_change().is_some_and(|next| {
            next.voters.iter().any(|peer| {
                self.learners.get(&peer.id).is_some_and(|p| {
                    (p.term != self.core.current_term_ || p.matched < cut)
                        && !self.image_request(p).is_some_and(|floor| cut >= floor)
                })
            })
        })
    }

    pub(super) fn admit_membership(
        &mut self,
        term: u64,
        change: MembershipChange,
        limit: Option<Arc<HandoffDeadline>>,
        reply: AdmissionReply,
    ) -> Result<(), String> {
        let deadline = limit.as_ref().map(|l| l.expires);
        let result = (|| {
            // The event loop supplies one stable observation. Descriptor checks
            // below preserve their existing priority over learner readiness.
            let admission = policy::Admission {
                healthy: self.failure.is_none(), maintenance: self.maintenance,
                leader: self.core.is_leader_, current: self.core.current_term_, requested: term,
                committed_term: self.position(self.core.commit_index_).term,
                pending: self.propagating.is_some() || self.pending_change().is_some(),
                last: self.core.raft_log_.last_index(),
            };
            match policy::admit(admission) {
                Some(policy::Refusal::Unavailable) => return Err(AdmissionError::Unavailable("host unavailable".into())),
                Some(policy::Refusal::NotLeader) => return Err(AdmissionError::NotLeader {
                    term: self.core.current_term_,
                    leader: (self.core.current_leader_id_ != u16::MAX).then_some(self.core.current_leader_id_),
                }),
                Some(policy::Refusal::Pending) => return Err(AdmissionError::MembershipPending),
                None => (),
            }
            let next = self
                .membership
                .change(admission.last + 1, &change)
                .map_err(AdmissionError::InvalidMembership)?;
            if let MembershipChange::Promote(id) = &change {
                let status = self.learner_status(*id, &self.learners[id], Instant::now());
                let progress = self.learners.get_mut(id).expect("validated learner");
                if !status.ready {
                    progress.wait_until = progress.wait_until.max(deadline);
                    return Err(AdmissionError::LearnerNotCaughtUp(status));
                }
                progress.wait_until = None;
            }
            Ok(next)
        })();
        match result {
            Ok(next) => self.handle(Message::Propose {
                _bytes: None,
                limit,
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
        if !self.core.is_leader_ {
            self.confirmed.clear();
            self.sent_through = 0;
            self.confirm_through = 0;
        }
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
        if self.core.is_leader_ && !self.learners.is_empty() {
            self.learner_log.update(&self.core)?;
        } else if !self.learner_log.totals.is_empty() {
            self.learner_log = LearnerLog::default();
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
                        permit: None,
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
        self.confirmed.clear();
        // In a 2→3 change B may have saved P and a later write together.
        // C must have that write to win B's vote if B missed the commit
        // and A stops. Later appends do not move the confirmation target.
        self.confirm_through = if next.voters.len() > self.membership.voters.len() {
            self.sent_through
        } else {
            0
        };
        self.sent_through = 0;
        self.membership = next;
        self.refresh_transports()
            .map_err(|e| format!("spawn Raft peer transport: {e}"))?;
        self.reset_timer();
        self.last_tick = Instant::now() - self.cfg.heartbeat_interval;
        Ok(())
    }

    // Only a current-term request that the existing image cannot satisfy
    // can release the pin. A missing or stale reply never does so.
    fn image_request(&self, p: &LearnerProgress) -> Option<u64> {
        (p.term == self.core.current_term_ && p.next == 0
            && (self.image.is_none() || self.core.snapidx_ < p.minimum_snapshot))
            .then_some(p.admitted.max(p.minimum_snapshot).max(self.membership.index))
    }

    /// Coalesce first-image requests once their committed admissions are
    /// applied. An established learner can reuse an older image and replay.
    pub(super) fn learner_checkpoint_floor(&self) -> Option<u64> {
        if !self.core.is_leader_ {
            return None;
        }
        self.learners.iter()
            .filter(|(peer, _)| **peer != self.cfg.node)
            .filter_map(|(_, p)| self.image_request(p))
            .min()
    }

    // A bounded promotion retry should be able to catch the retained tail.
    // Never pin a missing first image, or wait past the request deadline.
    pub(super) fn waiting_for_promotion(&self, cut: u64) -> bool {
        let now = Instant::now();
        self.core.is_leader_ && self.learners.values().any(|p| {
            p.term == self.core.current_term_ && p.wait_until.is_some_and(|end| now < end)
                && p.matched < cut && p.next > 0 && p.matched >= self.core.snapidx_
                && p.confirmed_since.is_some_and(|time|
                    now.saturating_duration_since(time) < self.cfg.election_timeout)
        })
    }

    pub(super) fn reserve_sends(&mut self) -> outbound::Grants {
        let mut waiting = self.outbound.start_round();
        let base = self.core.raft_log_.base();
        let last = self.core.raft_log_.last_index();
        for ordinal in 0..self.core.peers_.len() {
            let peer = self.core.peer_site_at(ordinal);
            let next = self.core.peers_.next_index(ordinal);
            // Phase 0 can retire old-term slots between here and selection.
            // Only this round's grants may authorize cloning a payload.
            self.core.peers_.set_batch_limit(ordinal, 0);
            if next == 0 || next > last || self.core.pending_rpcs_.in_flight(peer).count_ > 0 {
                continue;
            }
            if next < base && (self.image.is_none() || self.snapshot_sending.contains(&peer)) {
                continue;
            }
            let cached = if next < base {
                self.catch_up.payload(peer, self.core.current_term_, self.core.peers_.match_index(ordinal))
            } else {
                None
            };
            waiting.add(peer, next, Some(ordinal), cached);
        }
        for (&peer, p) in &self.learners {
            if p.term != self.core.current_term_
                || p.inflight.is_some()
                || p.next > last
                || (p.next < base && self.image.is_none())
                || (p.next == 0 && self.core.snapidx_ < p.minimum_snapshot)
            {
                continue;
            }
            let cached = if p.next != 0 && p.next < base {
                self.catch_up.payload(peer, p.term, p.matched)
            } else {
                None
            };
            waiting.add(peer, p.next, None, cached);
        }
        self.outbound
            .reserve(&mut self.core, self.cfg.snapshot_chunk_bytes, waiting)
    }

    pub(super) fn replicate_learners(&mut self, grants: &mut outbound::Grants) {
        let term = self.core.current_term_;
        let last = self.core.raft_log_.last_index();
        let mut jobs = Vec::new();
        for (&peer, progress) in &mut self.learners {
            if peer == self.cfg.node {
                continue;
            }
            if progress.term != term {
                progress.term = term;
                progress.wait_until = None;
                progress.next = last + 1;
                progress.minimum_snapshot = 0;
                progress.matched = 0;
                progress.matched_bytes = 0;
                progress.confirmed_since = None;
                progress.inflight = None;
            }
            if progress.inflight.is_some() {
                continue;
            }
            let next = progress.next.min(last + 1);
            // Defer capture until the peer responds. An established learner
            // may reuse an older image and replay the retained history.
            if next == 0 && (self.image.is_none() || self.core.snapidx_ < progress.minimum_snapshot)
            {
                // schedule_apply handles this request alongside log pressure.
                continue;
            }
            if next < self.core.raft_log_.base() {
                if next != 0 && self.catch_up.payload(peer, term, progress.matched).is_some() {
                    if let Some(permit) = grants.take(peer) {
                        let (request, end) = self.catch_up.append(peer, term, progress.matched)
                            .expect("reserved catch-up batch");
                        let Request::Append { previous, batch, .. } = &request else { unreachable!() };
                        // An offered batch can overlap an already confirmed
                        // prefix. Count only the newly acknowledged payload.
                        let skip = (progress.matched - previous.index) as usize;
                        let bytes = batch.0[skip..].iter()
                            .map(|(_, command)| u128::from(command.size())).sum::<u128>();
                        progress.inflight = Some(Transfer {
                            snapshot: false,
                            entries: batch.0.len() as u64,
                            deferred: false,
                            bytes: progress.matched_bytes + bytes,
                        });
                        jobs.push((peer, Job::Rpc {
                            request, permit: Some(permit),
                            tag: Tag::LearnerAppend { peer, term, end },
                        }));
                    }
                    continue;
                }
                if let (Some(image), Some(permit)) = (self.image.clone(), grants.take(peer)) {
                    progress.inflight = Some(Transfer {
                        snapshot: true,
                        entries: 0,
                        deferred: false,
                        bytes: self.learner_log.through(image.reference.position.index),
                    });
                    jobs.push((
                        peer,
                        Job::Snapshot {
                            permit,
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
            let permit = grants.take(peer);
            let deferred = next <= last && permit.is_none();
            // A tip probe is safe while the data budget is exhausted. A
            // rejection of this speculative probe cannot rewind real progress.
            let Some(batch) = raft_core::send_capture::capture(
                &self.core,
                if deferred { last + 1 } else { next },
                self.outbound.limit(peer) as usize,
                BATCH_BYTES,
            ) else {
                continue;
            };
            let end = batch.previous + batch.entries.len() as u64;
            let previous = Position { index: batch.previous, term: batch.previous_term };
            progress.inflight = Some(Transfer {
                snapshot: false,
                entries: batch.entries.len() as u64,
                deferred,
                bytes: self.learner_log.through(end),
            });
            jobs.push((
                peer,
                Job::Rpc {
                    permit,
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
        for (peer, job) in jobs {
            self.send(peer, job);
        }
    }

    /// A follower can compact a committed prefix independently. Its boundary
    /// is a hint for the next prevLogIndex, never a durable acknowledgement.
    pub(super) fn probe_after_rejection(
        &self,
        previous: u64,
        cut: Position,
        last: u64,
    ) -> Option<u64> {
        (previous < cut.index
            && cut.index <= last
            && cut.term > 0
            && self.core.snapidx_ <= cut.index
            && cut.index <= self.core.raft_log_.last_index()
            && self.position(cut.index) == cut)
            .then(|| cut.index + 1)
    }

    pub(super) fn learner_reply(
        &mut self,
        peer: u16,
        term: u64,
        end: u64,
        result: Result<Response, String>,
        snapshot: bool,
        started: Instant,
    ) {
        let probe = match &result {
            Ok(Response::Append {
                accepted: false,
                compacted: Some((compacted, _)),
                last,
                ..
            }) if !snapshot => self.learners.get(&peer).and_then(|p| {
                self.probe_after_rejection(p.next.saturating_sub(1), *compacted, *last)
            }),
            _ => None,
        };
        let Some(progress) = self.learners.get_mut(&peer) else {
            return;
        };
        if progress.term != term || self.core.current_term_ != term || !self.core.is_leader_ {
            return;
        }
        let Some(transfer) = progress.inflight.take() else {
            return;
        };
        self.outbound.observe(peer, transfer.entries, &result);
        if matches!(result, Ok(Response::NeedsSnapshot)) {
            self.catch_up.finish(peer);
            // A blank learner cannot use an older image or log entries alone.
            // Zero next forces the snapshot path through the same byte budget.
            progress.next = 0;
            progress.minimum_snapshot = self.membership.index;
            progress.matched = 0;
            progress.matched_bytes = 0;
            progress.confirmed_since = None;
            self.last_tick = Instant::now() - self.cfg.heartbeat_interval;
            return;
        }
        let (reply_term, accepted, remote_last) = match result {
            Ok(Response::Append {
                term,
                accepted,
                last,
                ..
            }) if !snapshot && (!accepted || last >= end) => (term, accepted, last),
            // The transport normalizes SnapshotCurrent only at Begin.
            // A raw SnapshotCurrent at Finish cannot certify a prefix.
            Ok(Response::Snapshot { term, accepted }) if snapshot => (term, accepted, 0),
            // A transport failure says nothing about the durable prefix.
            // Retry on the next heartbeat instead of spinning while offline.
            _ => {
                if snapshot {
                    self.catch_up.finish(peer);
                }
                return;
            }
        };
        if policy::learner_reply(self.core.is_leader_, term, self.core.current_term_,
            reply_term, accepted, end, self.core.raft_log_.last_index()) {
            if end >= progress.matched {
                progress.matched = end;
                progress.matched_bytes = transfer.bytes;
            }
            progress.next = progress.matched + 1;
            progress.confirmed_since = Some(started);
            self.catch_up.matched(peer, end, self.core.commit_index_);
        } else if !snapshot && !accepted && reply_term == term && !transfer.deferred {
            self.catch_up.finish(peer);
            // A returning learner can have compacted past our image. Its last
            // index is only a probe hint, never a match or a fresh answer.
            if let Some(next) = probe {
                progress.next = next;
            } else if remote_last > 0
                && remote_last >= self.core.snapidx_
                && remote_last < progress.next.saturating_sub(1)
            {
                progress.next = remote_last + 1;
            } else {
                progress.next = 0;
                // If even the learner's own tip conflicts, don't keep
                // offering an old cut that the peer can no longer replay.
                progress.minimum_snapshot = if remote_last > self.core.snapidx_ {
                    self.core.commit_index_.max(self.core.raft_log_.base())
                } else {
                    0
                };
            }
            progress.matched = 0;
            progress.matched_bytes = 0;
            progress.confirmed_since = None;
        } else {
            if snapshot {
                self.catch_up.finish(peer);
            }
            return;
        }
        if progress.matched < self.core.raft_log_.last_index() {
            self.last_tick = Instant::now() - self.cfg.heartbeat_interval;
        }
    }
}
