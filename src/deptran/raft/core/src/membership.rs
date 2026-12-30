//! Concrete committed-configuration installation. Peer ordinals are rebuilt;
//! progress is retained by permanent server identity, never by old ordinal.
use crate::*;
use vstd::prelude::*;

verus! {
pub struct MemberProgress {
    pub site: u16,
    pub next: u64,
    pub matched: u64,
}

// [fix, F33] (whole item) A commit report on a refused vote.
/// The sender's term and a committed position, independent of a vote grant.
pub struct CommitInfo {
    pub term: u64,
    pub index: u64,
    pub entry_term: u64,
}

pub open spec fn shared<C>(core: &RaftCore<C>, info: CommitInfo) -> bool {
    &&& info.term == core.current_term_
    &&& 0 < info.index == core.commit_index_
    &&& info.entry_term == crate::send_refinement::previous_term(core, info.index)
}

pub open spec fn can_learn<C>(core: &RaftCore<C>, info: CommitInfo, same_prefix: bool) -> bool {
    &&& same_prefix && !core.is_leader_ && info.term <= core.current_term_
    &&& core.commit_index_ < info.index <= core.raft_log_.spec_last_index()
    &&& info.entry_term == crate::send_refinement::previous_term(core, info.index)
}

// [fix, F33] (whole item) Recover a lost removal notice after a change of term.
impl<C: Clone> RaftCore<C> {
    /// A retired voter can still report its durable commit, including at a
    /// checkpoint boundary. It does not participate in another election.
    pub fn share_commit(&self) -> (r: Option<CommitInfo>)
        requires self.inv(),
        ensures r is Some <==> self.commit_index_ > 0,
            r is Some ==> shared(self, r->0),
    {
        let index = self.commit_index_;
        if index == 0 { return None; }
        let entry_term = if index == self.snapidx_ {
            self.snapterm_ as u64
        } else {
            self.raft_log_.get(index)?.term() as u64
        };
        Some(CommitInfo { term: self.current_term_, index, entry_term })
    }

    /// Learn only an already saved, matching prefix. No vote, role, term,
    /// match index or heartbeat evidence comes from the commit receipt.
    pub fn learn_commit(&mut self, info: CommitInfo, same_prefix: bool, out: &mut CoreOutput) -> (yes: bool)
        requires old(self).inv(), old(out).unmarked(),
        ensures
            final(self).inv(),
            yes <==> can_learn(old(self), info, same_prefix),
            !yes ==> *final(self) == *old(self) && *final(out) == *old(out),
            yes ==> *final(self) == (RaftCore { commit_index_: info.index, ..*old(self) }),
            yes ==> final(out).spec_persist() == Some(PersistNote {
                hard_: true, term_: old(self).current_term_, vote_: old(self).vote_for_,
                commit_: info.index, log_from_: 0, snap_: None,
            }),
    {
        if !same_prefix || self.is_leader_ || info.term > self.current_term_
            || info.index <= self.commit_index_ {
            return false;
        }
        let Some(entry) = self.raft_log_.get(info.index) else { return false; };
        if entry.term() as u64 != info.entry_term { return false; }
        out.push(CoreAction::apply_range(self.commit_index_, info.index));
        self.commit_index_ = info.index;
        out.finish_persist(true, self.current_term_, self.vote_for_, info.index);
        proof { reveal(finished_note); }
        true
    }
}

pub open spec fn installation_frame<C>(pre: &RaftCore<C>, post: &RaftCore<C>, members: Seq<u16>) -> bool {
    &&& post.config_members_@ == members
    &&& *post == (RaftCore {
        config_members_: post.config_members_, peer_sites_: post.peer_sites_, peers_: post.peers_,
        gated_: members.contains(pre.site_id_),
        pending_rpcs_: post.pending_rpcs_, authority_rounds_: post.authority_rounds_,
        pending_leader_term_: None, round_: post.round_,
        read_quorum_confirmed_term_: 0, read_quorum_confirmed_round_: 0,
        req_voting_: false, election_in_progress_: false,
        is_leader_: pre.is_leader_ && members.contains(pre.site_id_),
        current_leader_id_: if members.contains(pre.current_leader_id_) {
            pre.current_leader_id_
        } else { RAFT_SERVER_INVALID_SITE_ID },
        ..*pre
    })
}

pub open spec fn progress_backed(peers: PeerTable, sites: Seq<u16>, progress: Seq<MemberProgress>) -> bool {
    forall|o:int| 0 <= o < peers.spec_len() ==> #[trigger] peers.spec_match(o) == 0
        || exists|k:int| 0 <= k < progress.len() && progress[k].site == sites[o]
            && progress[k].matched == peers.spec_match(o)
}

impl<C: Clone> RaftCore<C> {
    /// The host has validated the committed successor and authenticated each
    /// progress observation. This method owns the concrete state mutation.
    pub fn install_voters(&mut self, members: Vec<u16>, progress: &[MemberProgress])
        requires
            old(self).inv(), sites_sorted(members@), members@.len() > 0,
            !members@.contains(RAFT_SERVER_INVALID_SITE_ID),
        ensures
            final(self).inv(), installation_frame(old(self), final(self), members@),
            progress_backed(final(self).peers_, final(self).peer_sites_@, progress@),
            final(self).round_.spec_nservers() == 0,
    {
        let ghost pre = *self;
        self.reset_round_state();
        self.config_members_ = members;
        self.gated_ = self.is_config_member(self.site_id_);
        self.rebuild_peer_tables(self.raft_log_.last_index() + 1);
        let ghost fresh = *self;
        let mut o: usize = 0;
        while o < self.peers_.len()
            invariant
                self.inv(), o <= self.peers_.spec_len(),
                *self == (RaftCore { peers_: self.peers_, ..fresh }),
                self.peers_.spec_len() == fresh.peers_.spec_len(),
                forall|j:int| o <= j < self.peers_.spec_len() ==> #[trigger] self.peers_.spec_match(j) == 0,
                progress_backed(self.peers_, self.peer_sites_@, progress@),
            decreases self.peers_.spec_len() - o,
        {
            let site = self.peer_site_at(o);
            let mut k: usize = 0;
            while k < progress.len()
                invariant_except_break self.peers_.spec_match(o as int) == 0,
                invariant
                    self.inv(), o < self.peers_.spec_len(), k <= progress@.len(),
                    *self == (RaftCore { peers_: self.peers_, ..fresh }),
                    self.peers_.spec_len() == fresh.peers_.spec_len(),
                    forall|j:int| o < j < self.peers_.spec_len() ==> #[trigger] self.peers_.spec_match(j) == 0,
                    progress_backed(self.peers_, self.peer_sites_@, progress@),
                    site == self.peer_sites_@[o as int],
                decreases progress@.len() - k,
            {
                if progress[k].site == site {
                    let ghost before = self.peers_;
                    self.peers_.accept_through(o, progress[k].matched, true, progress[k].next);
                    self.peers_.set_next_index(o, progress[k].next);
                    proof {
                        assert forall|j:int| 0 <= j < self.peers_.spec_len()
                            implies #[trigger] self.peers_.spec_match(j) == 0
                            || exists|n:int| 0 <= n < progress@.len() && progress@[n].site == self.peer_sites_@[j]
                                && progress@[n].matched == self.peers_.spec_match(j) by {
                            if j == o { assert(progress@[k as int].matched == self.peers_.spec_match(j)); }
                            else { assert(before.spec_match(j) == self.peers_.spec_match(j)); }
                        }
                    }
                    break;
                }
                k += 1;
            }
            o += 1;
        }
        self.read_quorum_confirmed_term_ = 0;
        self.read_quorum_confirmed_round_ = 0;
        self.req_voting_ = false;
        self.election_in_progress_ = false;
        if !self.gated_ { self.is_leader_ = false; }
        if !self.is_config_member(self.current_leader_id_) {
            self.current_leader_id_ = RAFT_SERVER_INVALID_SITE_ID;
        }
        assert(installation_frame(&pre, self, self.config_members_@));
    }
}
}
