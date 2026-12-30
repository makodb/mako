// RaftCore -- the state the protocol decides over -- and the core calls
// made on it from the election and the inbound RPC handlers.
//
// [move, M1] From src/deptran/raft/shell/server_h.rs; the
// command is the type parameter C (M11) and logging is records in the
// output (M7).

#[allow(unused_imports)]
use crate::*;
#[allow(unused_imports)]
use vstd::pervasive::runtime_assert;
use vstd::prelude::*;

verus! {

#[repr(C)]
pub struct RaftCore<C> {
    // The native Rust host initializes this identity before configuration.
    // There is no C++ server object or mirrored identity.
    pub site_id_: u16,
    pub partition_id_: u32,
    pub loc_id_: u32,
    // The core owns the log and peers used by protocol transitions.
    pub raft_log_: RaftLog<C>,
    pub peers_: PeerTable,
    // Election cluster.
    pub election_term_: i64,
    pub election_timeout_us_: u64,
    pub election_timer_generation_: u64,
    pub vote_for_: u16,
    // Leadership, and the campaign in progress.
    pub is_leader_: bool,
    pub req_voting_: bool,
    pub election_in_progress_: bool,
    pub current_leader_id_: u16,
    pub last_heartbeat_time_: u64,
    // Read-index evidence: the round counter and the newest confirmed proof.
    pub heartbeat_round_: u64,
    pub read_quorum_confirmed_term_: u64,
    pub read_quorum_confirmed_round_: u64,
    // Log store: the term the server is in, and the three indices that bound
    // the log. NOTE the historical naming -- these four are the only members
    // in the class without a trailing underscore.
    pub current_term_: u64,
    pub commit_index_: u64,
    pub execute_index_: u64,
    // Snapshot boundary.
    pub snapidx_: u64,
    pub snapterm_: i64,
    // [move, M1] The heartbeat round, formerly the driver's own
    // HeartbeatRoundState (server_cc.rs). At most one AppendEntries in flight
    // per follower; a synchronous follower may take longer than one heartbeat
    // interval, and its slot lets a later round consume the acknowledgement.
    pub pending_rpcs_: PendingTable,
    pub authority_rounds_: AuthorityLedger,
    pub pending_leader_term_: Option<u64>,
    // PHASE 0 establishes every field of this each round, so it needs no
    // reset; when PHASE 0 declines the round, phases 1-3 never read it.
    pub round_: HeartbeatRoundScope,
    // [move, M1] The configuration and the ordinal peer table, from
    // RaftServerBase, so a role change can rebuild the peers in the core.
    //
    // a std::set (current_config_) mirrored into this vector, because a
    // std::set is opaque to Rust; the set is gone and this is the only copy.
    // Sorted and duplicate-free is not cosmetic -- the round membership and
    // the authority ledger's set-equality check both rely on it -- so the
    // one writer (Setup) sorts and dedups before filling it.
    pub config_members_: Vec<u16>,
    // Ordinal peer table, rebuilt whenever the configuration changes.
    pub peer_sites_: Vec<u16>,
    // [fix, F5] Whether Setup found the verified configuration
    // (enter_gates): [fix, F32] no restart without the saved term and vote,
    // failover on, and a configuration that contains this server. Set
    // once, never cleared.
    pub gated_: bool,
    // [move, M1] raft_on_append_entries' decode scratch, from
    // RaftServerBase: one term per encoded entry of the append being
    // handled, valid only inside that call. Kept across calls so a decode
    // never allocates.
    pub decoded_terms_: Vec<i64>,
    // [M12] The proof's state (Verus only, so a plain build has
    // none of it): the ghost log of the core's actions, and the spec fields
    // the core keeps no copy of -- the votes a campaign holds (V1), the
    // leader's match and next tables as the spec sees them (V2, V3).
    #[cfg(verus_keep_ghost)]
    pub g_log_: Ghost<Seq<glr::protocol::Raft::ghost_log::Entry>>,
    #[cfg(verus_keep_ghost)]
    pub g_votes_: Ghost<Set<int>>,
    #[cfg(verus_keep_ghost)]
    pub g_match_: Ghost<Map<u64, u64>>,
    #[cfg(verus_keep_ghost)]
    pub g_next_: Ghost<Map<u64, u64>>,
    // [M12] persistence (Part A): the records the steps' notes have made,
    // the number the next Ready mark carries
    #[cfg(verus_keep_ghost)]
    pub g_seq_: Ghost<int>,
    // [Part B] the InstallSnapshot step is handling: its sender and the
    // prefix it carries (ghost: the leader's view through the boundary)
    #[cfg(verus_keep_ghost)]
    pub g_inbox_: Ghost<(int, Seq<glr::protocol::Raft::types::LLogEntry>)>,
}

impl<C> RaftCore<C> {
    // What every core call keeps (ghost): the configuration's facts below,
    // and a peer table that is the configuration without this server.
    pub open spec fn inv(&self) -> bool {
        &&& self.inv_config()
        &&& self.inv_peers()
    }

    // The peer table and its site list, of one length, are the
    // configuration without this server.
    pub open spec fn inv_peers(&self) -> bool {
        &&& self.peers_.spec_len() == self.peer_sites_@.len()
        &&& self.peer_sites_@.len()
                + (if self.config_members_@.contains(self.site_id_) { 1int } else { 0int })
                == self.config_members_@.len()
        // [M12] the peers are members other than this server, in order
        &&& sites_sorted(self.peer_sites_@)
        &&& forall|o: int| 0 <= o < self.peer_sites_@.len()
                ==> self.config_members_@.contains(#[trigger] self.peer_sites_@[o])
                    && self.peer_sites_@[o] != self.site_id_
    }

    // Everything else (ghost): the log's layout, the term below the index
    // ceiling, snapidx_ <= commit_index_ <= the last index with the log
    // starting right after the snapshot boundary ([M12] P2: was "at or
    // below"; every boundary move compacts through it), a sorted
    // configuration, the round state, and the gate's facts.
    pub open spec fn inv_config(&self) -> bool {
        &&& self.raft_log_.wf()
        &&& (self.current_term_ as int) < raft_index_limit()
        &&& self.snapidx_ <= self.commit_index_
        &&& (self.commit_index_ as int) <= self.raft_log_.spec_last_index()
        &&& self.raft_log_.spec_base() == self.snapidx_ as int + 1
        &&& sites_sorted(self.config_members_@)
        &&& self.authority_rounds_.wf()
        &&& self.round_.wf()
        // an opened round admitted exactly the configuration
        &&& (self.round_.spec_nservers() == 0 || {
            &&& self.round_.spec_nservers() == self.config_members_@.len()
            &&& forall|x: u16| self.round_.spec_is_member(x) == self.config_members_@.contains(x)
        })
        // round ids are fresh within a leadership epoch
        &&& (self.heartbeat_round_ == u64::MAX
            || self.pending_leader_term_ != Some(self.current_term_)
            || self.authority_rounds_.spec_ids_below(self.heartbeat_round_))
        // a leader runs no campaign; an epoch's term never passes the
        // current term, and a campaign's is strictly above it
        &&& (self.is_leader_ ==> !self.election_in_progress_)
        // [M12] a campaign's term is a term (start_election's copy of one)
        &&& self.election_term_ >= 0
        &&& (self.pending_leader_term_ matches Some(t) ==> t <= self.current_term_)
        &&& (self.election_in_progress_ ==> (self.pending_leader_term_ matches Some(t) ==> t < self.current_term_))
        // the gate (F5): inside the verified configuration the configuration
        // contains this server
        &&& (self.gated_ ==> self.config_members_@.contains(self.site_id_))
    }
}

#[allow(clippy::new_without_default)]
impl<C: Clone> RaftCore<C> {
    pub fn new() -> (r: RaftCore<C>)
        ensures
            r.inv(),
            r.fresh(),  // [M12] (coupling::lemma_new_ginv: ginv)
    {
        RaftCore {
            // Overwritten by set_identity before configuration.
            site_id_: u16::MAX,
            partition_id_: 0,
            loc_id_: u32::MAX,
            raft_log_: RaftLog::new(),
            peers_: PeerTable::new(),
            election_term_: 0,
            election_timeout_us_: 0,
            election_timer_generation_: 0,
            // INVALID_SITEID is (siteid_t)-1 and siteid_t is uint16_t.
            vote_for_: u16::MAX,
            is_leader_: false,
            req_voting_: false,
            election_in_progress_: false,
            current_leader_id_: u16::MAX,
            last_heartbeat_time_: 0,
            heartbeat_round_: 0,
            read_quorum_confirmed_term_: 0,
            read_quorum_confirmed_round_: 0,
            current_term_: 0,
            commit_index_: 0,
            execute_index_: 0,
            snapidx_: 0,
            snapterm_: 0,
            pending_rpcs_: PendingTable::new(),  // [move, M1]
            authority_rounds_: AuthorityLedger::new(),  // [move, M1]
            pending_leader_term_: None,  // [move, M1]
            round_: HeartbeatRoundScope::new(),  // [move, M1]
            config_members_: Vec::new(),  // [move, M1]
            peer_sites_: Vec::new(),  // [move, M1]
            gated_: false,  // [fix, F5]
            decoded_terms_: Vec::new(),  // [move, M1]
            #[cfg(verus_keep_ghost)]
            g_log_: Ghost(Seq::empty()),  // [M12]
            #[cfg(verus_keep_ghost)]
            g_votes_: Ghost(Set::empty()),  // [M12]
            #[cfg(verus_keep_ghost)]
            g_match_: Ghost(Map::empty()),  // [M12]
            #[cfg(verus_keep_ghost)]
            g_next_: Ghost(Map::empty()),  // [M12]
            #[cfg(verus_keep_ghost)]
            g_seq_: Ghost(0),  // [M12]
            #[cfg(verus_keep_ghost)]
            g_inbox_: Ghost((0, Seq::empty())),  // [Part B]
        }
    }

    // The host sets the three IDs before adding configuration members.
    pub fn set_identity(&mut self, loc_id: u32, site_id: u16, partition_id: u32)
        requires
            old(self).inv(),
            // the host contract: the identity comes before the configuration
            old(self).config_members_@.len() == 0,
        ensures
            old(self).fresh() ==> final(self).fresh(),
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(self).inv(),
            final(self).site_id_ == site_id,
            // [M12] nothing the spec sees moves (no membership yet, and no
            // action taken: the role a vote would bind is Follower)
            final(self).g_log_ == old(self).g_log_,
            old(self).ginv() && old(self).g_log_@.len() == 0 ==> final(self).ginv(),
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        proof {
            if old(self).g_log_@.len() == 0 {
                assert(old(self).g_log_@ =~= Seq::<glr::protocol::Raft::ghost_log::Entry>::empty());
            }
        }
        self.loc_id_ = loc_id;
        self.site_id_ = site_id;
        self.partition_id_ = partition_id;
    }

    // [move, M1] (whole item) LoadCurrentConfig's write: the partition's members, as the
    // config kernel lists them. [fix, F5] The peer table is built in the
    // same call (next index 1, as HeartbeatPrologue builds it), so the core
    // is consistent from Setup on rather than from the heartbeat loop's
    // first round; HeartbeatPrologue's rebuild still runs and finds the
    // same table.
    pub fn configure(&mut self, members: &[u16])
        requires
            old(self).inv(),
            !old(self).gated_,
            // the host contract: once, at Setup, before any round opened
            old(self).round_.spec_nservers() == 0,
            // the config kernel's contract: sorted and duplicate-free
            sites_sorted(members@),
        ensures
            *final(self)==(RaftCore {config_members_:final(self).config_members_,peer_sites_:final(self).peer_sites_,
                peers_:final(self).peers_,g_log_:final(self).g_log_,..*old(self)}),
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(self).inv(),
            final(self).config_members_@ == members@,
            final(self).site_id_ == old(self).site_id_,
            // [M12] the LoadConfig segment, on a core no action has touched
            // (the host contract: no member is the sentinel site)
            old(self).ginv() && old(self).g_log_@.len() == 0
                && !members@.contains(RAFT_SERVER_INVALID_SITE_ID) ==> final(self).ginv(),
            // [M12] persistence: the log only grows
            old(self).ginv() && old(self).g_log_@.len() == 0
                && !members@.contains(RAFT_SERVER_INVALID_SITE_ID)
                ==> crate::coupling::plain_ext(old(self).g_log_@, final(self).g_log_@),
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        let ghost on = self.ginv() && self.g_log_@.len() == 0
            && !members@.contains(RAFT_SERVER_INVALID_SITE_ID);
        self.config_members_.clear();
        let mut i: usize = 0;
        while i < members.len()
            invariant
                i <= members@.len(),
                self.config_members_@ == members@.subrange(0, i as int),
                *self == (RaftCore { config_members_: self.config_members_, ..*old(self) }),
            decreases members@.len() - i,
        {
            self.config_members_.push(members[i]);
            i += 1;
        }
        proof {
            assert(members@.subrange(0, members@.len() as int) == members@);
        }
        self.rebuild_peer_tables(1);
        proof {
            if on {
                let ghost pre = *old(self);
                self.g_log_@ = crate::coupling::load_config_log(self.n_view());
                crate::coupling::lemma_load_config(&pre, self);
                crate::coupling::lemma_ext_all::<C>(pre.g_log_@);  // persistence
            }
        }
    }

    // [fix, F5] (whole item) verified_config_ok's decision, made by the core:
    // [fix, F32] not a memory build's restart from a snapshot
    // image (none restarts in place), failover on,
    // and a configuration containing this server. Snapshots and a compacted
    // log are inside it since the snapshot coupling (Part B). When it holds
    // the core remembers it, and its invariant carries the facts.
    pub fn enter_gates(&mut self, unsaved_restart: bool, failover: bool) -> (r: bool)
        requires old(self).inv(),
        ensures
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(self).inv(),
            r ==> final(self).gated_,
            old(self).ginv() ==> final(self).ginv(),  // [M12] unseen by the spec
            final(self).g_log_ == old(self).g_log_,  // [M12]
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        let contains_self: bool = self.is_config_member(self.site_id_);
        let ok: bool = !unsaved_restart && failover && contains_self;
        if ok {
            self.gated_ = true;
        }
        ok
    }

    // [move, M1] What a fresh HeartbeatDriver used to start with: each run of
    // the heartbeat loop begins with an empty round state, as before.
    pub fn reset_round_state(&mut self)
        requires old(self).inv(),
        ensures
            *final(self) == (RaftCore {
                pending_rpcs_: final(self).pending_rpcs_,
                authority_rounds_: final(self).authority_rounds_,
                pending_leader_term_: None, round_: final(self).round_, ..*old(self)
            }),
            final(self).round_.spec_nservers() == 0,
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(self).inv(),
            old(self).ginv() ==> final(self).ginv(),  // [M12] unseen by the spec
            final(self).g_log_ == old(self).g_log_,  // [M12]
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        self.pending_rpcs_ = PendingTable::new();
        self.authority_rounds_ = AuthorityLedger::new();
        self.pending_leader_term_ = None;
        self.round_ = HeartbeatRoundScope::new();
    }

    // [move, M1] RaftServerBase::RebuildPeerTables. Rebuilds the ordinal
    // peer table from the configuration.
    pub fn rebuild_peer_tables(&mut self, next_index: u64)
        requires old(self).inv_config(),
        ensures
            *final(self) == (RaftCore { peers_: final(self).peers_,
                peer_sites_: final(self).peer_sites_, ..*old(self) }),
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(self).inv(),
            final(self).raft_log_ == old(self).raft_log_,
            final(self).current_term_ == old(self).current_term_,
            final(self).commit_index_ == old(self).commit_index_,
            final(self).snapidx_ == old(self).snapidx_,
            final(self).election_in_progress_ == old(self).election_in_progress_,
            final(self).pending_leader_term_ == old(self).pending_leader_term_,
            final(self).config_members_ == old(self).config_members_,
            final(self).site_id_ == old(self).site_id_,
            final(self).round_ == old(self).round_,
            final(self).is_leader_ == old(self).is_leader_,
            final(self).heartbeat_round_ == old(self).heartbeat_round_,
            final(self).authority_rounds_ == old(self).authority_rounds_,
            final(self).pending_rpcs_ == old(self).pending_rpcs_,
            final(self).decoded_terms_ == old(self).decoded_terms_,
            final(self).g_log_ == old(self).g_log_,  // [M12]
            final(self).g_votes_ == old(self).g_votes_,  // [M12]
            final(self).g_match_ == old(self).g_match_,  // [M12]
            final(self).g_next_ == old(self).g_next_,  // [M12]
            final(self).vote_for_ == old(self).vote_for_,
            final(self).election_term_ == old(self).election_term_,
            final(self).snapterm_ == old(self).snapterm_,
            final(self).snapidx_ == old(self).snapidx_,  // [Part B]
            final(self).gated_ == old(self).gated_,
            forall|o: int| 0 <= o < final(self).peers_.spec_len()
                ==> #[trigger] final(self).peers_.spec_match(o) == 0,  // [M12]
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        self.peer_sites_.clear();
        let mut self_is_a_member: bool = false;
        let mut i: usize = 0;
        while i < self.config_members_.len()
            invariant
                i <= self.config_members_@.len(),
                self.config_members_@ == old(self).config_members_@,
                sites_sorted(self.config_members_@),
                // the sites copied so far: config[0..i] without this site
                self.peer_sites_@.len() + (if self_is_a_member { 1int } else { 0int }) == i,
                self_is_a_member <==> exists|k: int| 0 <= k < i && self.config_members_@[k] == self.site_id_,
                self.site_id_ == old(self).site_id_,
                // [M12] in order, members before position i, not this server
                sites_sorted(self.peer_sites_@),
                forall|o: int| 0 <= o < self.peer_sites_@.len()
                    ==> self.peer_sites_@[o] != self.site_id_
                        && exists|k: int| 0 <= k < i && self.config_members_@[k] == #[trigger] self.peer_sites_@[o],
            decreases self.config_members_@.len() - i,
        {
            let peer_id: u16 = self.config_members_[i];
            if peer_id == self.site_id_ {
                self_is_a_member = true;
            } else {
                let ghost before = self.peer_sites_@;
                self.peer_sites_.push(peer_id);
                proof {
                    // every earlier peer is an earlier member, so below this one
                    assert forall|o: int| 0 <= o < before.len() implies before[o] < peer_id by {
                        let k = choose|k: int| 0 <= k < i && self.config_members_@[k] == before[o];
                    }
                    assert forall|o: int| 0 <= o < self.peer_sites_@.len() implies
                        self.peer_sites_@[o] != self.site_id_
                        && exists|k: int| 0 <= k < i + 1 && self.config_members_@[k] == #[trigger] self.peer_sites_@[o] by {
                        if o < before.len() {
                            let k = choose|k: int| 0 <= k < i && self.config_members_@[k] == before[o];
                            assert(self.config_members_@[k] == self.peer_sites_@[o]);
                        } else {
                            assert(self.config_members_@[i as int] == self.peer_sites_@[o]);
                        }
                    }
                }
            }
            i += 1;
        }
        proof {
            assert forall|o: int| 0 <= o < self.peer_sites_@.len()
                implies self.config_members_@.contains(#[trigger] self.peer_sites_@[o]) by {
                let k = choose|k: int| 0 <= k < i && self.config_members_@[k] == self.peer_sites_@[o];
            }
        }
        let followers: usize = self.peer_sites_.len();
        self.peers_.reset(followers, next_index);
        // The C++ computed this as set.size() minus set.count(self); the
        // membership flag above is the same statement over a sorted vector.
        let expected: usize = if self_is_a_member {
            self.config_members_.len() - 1
        } else {
            self.config_members_.len()
        };
        runtime_assert(self.peers_.len() == expected);  // [move, M10]
    }

    // [move, M1] The site id at an ordinal of the peer table.
    pub fn peer_site_at(&self, ordinal: usize) -> (r: u16)
        requires ordinal < self.peer_sites_@.len(),
        ensures r == self.peer_sites_@[ordinal as int],  // [M12]
    {
        self.peer_sites_[ordinal]
    }

    // [move, M1] `current_config_.count(site) != 0`, over the cached vector.
    // A linear scan of three to five sorted u16s, which is what the std::set
    // lookup it replaces cost anyway.
    pub fn is_config_member(&self, site: u16) -> (r: bool)
        ensures r == self.config_members_@.contains(site),
    {
        let mut i: usize = 0;
        while i < self.config_members_.len()
            invariant
                i <= self.config_members_@.len(),
                forall|k: int| 0 <= k < i ==> self.config_members_@[k] != site,
            decreases self.config_members_@.len() - i,
        {
            if self.config_members_[i] == site {
                proof { assert(self.config_members_@[i as int] == site); }
                return true;
            }
            i += 1;
        }
        false
    }

    // [move, M1] Linear scan of a fixed, tiny table (replica counts are 3
    // or 5). Returns peers_.len() when the site is not a follower of this
    // leader, which is the "removed follower" case PHASE 2 guards against.
    // Deliberately an ordinal rather than a reference: an ordinal cannot
    // dangle across an RPC send or a re-entrant completion callback.
    pub fn peer_ordinal(&self, site: u16) -> (r: usize)
        requires self.inv(),
        ensures
            r <= self.peers_.spec_len(),
            // [M12] the follower's ordinal, or len when it is no peer
            r < self.peers_.spec_len() ==> self.peer_sites_@[r as int] == site,
    {
        let mut ord: usize = 0;
        while ord < self.peer_sites_.len()
            invariant
                ord <= self.peer_sites_@.len(),
                self.peer_sites_@.len() == self.peers_.spec_len(),
            decreases self.peer_sites_@.len() - ord,
        {
            if self.peer_sites_[ord] == site {
                return ord;
            }
            ord += 1;
        }
        self.peers_.len()
    }

    // [move, M3] RaftServerBase::AppendLocal's append: one entry at the
    // current term, with its command's metadata as the shell asked it
    // (raft_command_meta). Reports the PRE-append tail: the new entry lands
    // at prev + 1. The caller holds mtx_.
    pub fn append_local(&mut self, cmd: C, has_value: bool,
                        is_tpc_commit: bool, kind: i32,
                        payload_bytes: u64) -> u64
        requires
            old(self).inv(),
            // the host contract: no index reaches the ceiling
            old(self).raft_log_.spec_has_room(),
        ensures
            crate::membership_coupling::append_effect(old(self),final(self),cmd),
            final(self).inv(),
            // [M12] a leader's proposal is LClientRequest (the host contract:
            // the shell proposes only while leading, under mtx_, and a
            // command with a value)
            old(self).ginv() && old(self).is_leader_ && has_value ==> final(self).ginv(),
            // [M12] persistence: the log only grows
            old(self).ginv() && old(self).is_leader_ && has_value
                ==> crate::coupling::plain_ext(old(self).g_log_@, final(self).g_log_@),
            // [M12] P2: one entry written, after the last
            final(self).raft_log_.spec_last_index() == old(self).raft_log_.spec_last_index() + 1,
            crate::coupling::log_fold(old(self), final(self),
                (old(self).raft_log_.spec_last_index() + 1) as u64, None),
    {
        let ghost pre = *self;
        let previous_index: u64 = self.raft_log_.last_index();
        let appended: u64 = self.raft_log_.append(RaftEntry::new(
            self.current_term_ as i64, cmd, has_value, is_tpc_commit, kind,
            payload_bytes));
        runtime_assert(appended == previous_index + 1);  // [move, M10]
        proof {
            if pre.ginv() && pre.is_leader_ && has_value {
                let e = self.raft_log_.view().last();
                assert(self.raft_log_.view() == pre.raft_log_.view().push(e));
                self.g_log_@ = crate::coupling::client_request_log(
                    pre.g_log_@, self.log_view(), crate::coupling::value_view(e.spec_cmd()));
                crate::coupling::lemma_client_request_ginv(&pre, self, e);
                crate::coupling::lemma_ext_all::<C>(pre.g_log_@);  // persistence
            }
            // [M12] P2: the log before the new entry is kept
            crate::coupling::lemma_fold_append(pre.raft_log_, self.raft_log_, (pre.snapidx_, pre.snapterm_));
        }
        previous_index
    }

    // [fix, F20] (whole item) A newer term seen outside a modeled message:
    // the InstallSnapshot handler's and its reply's raise, formerly written
    // by the shell itself (shell/server_h.rs), moved into a step so a persist
    // note covers it; since F27 and F28 inside those messages' own steps. As SettleElection's higher-term branch: the term
    // raised, the vote and leader hint cleared, the role dropped, the
    // campaign over. A term at or below the current one changes nothing.
    pub fn observe_term(&mut self, term: u64, stopped: bool, failover: bool,
                        out: &mut CoreOutput)
        requires
            old(self).inv(),
            (term as int) < raft_index_limit(),
        ensures
            crate::term_refinement::observed(old(self),final(self),term),
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            // [Part B] the raise: the term, no vote, a follower; nothing the
            // spec sees beyond the step-down moves
            term <= old(self).current_term_ ==> *final(self) == *old(self),
            term > old(self).current_term_ ==> final(self).current_term_ == term
                && final(self).vote_for_ == RAFT_SERVER_INVALID_SITE_ID
                && !final(self).is_leader_ && !final(self).election_in_progress_,
            final(self).raft_log_ == old(self).raft_log_,
            final(self).commit_index_ == old(self).commit_index_,
            final(self).config_members_ == old(self).config_members_,
            final(self).site_id_ == old(self).site_id_,
            final(self).snapterm_ == old(self).snapterm_,
            final(self).snapidx_ == old(self).snapidx_,
            final(self).peer_sites_ == old(self).peer_sites_,
            final(self).peers_ == old(self).peers_,
            final(self).gated_ == old(self).gated_,
            final(self).g_log_ == old(self).g_log_,
            final(self).g_match_ == old(self).g_match_,
            final(self).g_next_ == old(self).g_next_,
            final(self).election_term_ == old(self).election_term_,
    {
        if term <= self.current_term_ {
            return;
        }
        let previous_term: u64 = self.current_term_;
        self.current_term_ = term;
        self.vote_for_ = RAFT_SERVER_INVALID_SITE_ID;
        self.current_leader_id_ =
            raft_server_leader_hint_after_transition(
                false, false, self.site_id_, self.current_leader_id_);
        if self.is_leader_ {
            self.step_down(stopped, failover, out);
        } else {
            self.set_is_leader(false, stopped, failover, out);
        }
        self.election_in_progress_ = false;
        self.req_voting_ = false;
        self.log_term_change("observed higher term outside a vote or append",
                             previous_term, self.current_term_,
                             RAFT_SERVER_INVALID_SITE_ID, out);
    }

    // [fix, F22] (whole item) Loads a recovered state:
    // term, vote, commit and the entries after the snapshot
    // boundary, last first. Refuses, changing nothing, a state no step
    // produces: a term at the ceiling or below the current one, a log that
    // does not start right after the boundary or would reach the ceiling, a
    // commit outside the boundary..last, a vote for a non-member or at term
    // 0 (no step votes before term 1), an entry without a value or of term
    // 0, terms that fall, start below the boundary's term or exceed the
    // stored term. Queues the apply of
    // boundary+1..commit; sets no persist note (step's caller sees none).
    #[allow(clippy::too_many_arguments)]
    pub fn restore(&mut self, term: u64, vote: u16, commit: u64,
                   snap_index: u64, snap_term: i64,  // [fix, F30]
                   entries_rev: Vec<RaftEntry<C>>, out: &mut CoreOutput) -> (r: bool)
        requires
            old(self).inv(),
            !old(self).gated_,
            old(self).raft_log_.spec_len() == 0,
        ensures
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            // [M12] refused: unchanged; taken: exactly the given state
            !r ==> *final(self) == *old(self),
            r ==> (final(self).current_term_ == term),
            r ==> (final(self).vote_for_ == vote),
            r ==> (final(self).commit_index_ == commit),
            r ==> (final(self).raft_log_.view() == old(self).raft_log_.view() + rev_seq(entries_rev@)),
            r ==> (forall|k: int| 0 <= k < entries_rev@.len() ==> (#[trigger] entries_rev@[k]).spec_has_value() && entries_rev@[k].spec_term() >= 1),
            r ==> (final(self).config_members_ == old(self).config_members_),
            r ==> (final(self).site_id_ == old(self).site_id_),
            r ==> (final(self).is_leader_ == old(self).is_leader_),
            r ==> (final(self).election_in_progress_ == old(self).election_in_progress_),
            r ==> (final(self).election_term_ == old(self).election_term_),
            // [fix, F30] the boundary: the recovered one, or as it was
            r && snap_index == 0 ==> (final(self).snapterm_ == old(self).snapterm_),
            r && snap_index == 0 ==> (final(self).snapidx_ == old(self).snapidx_),
            // [Part B] a restore without a boundary keeps the log's base and prefix
            r && snap_index == 0 ==> final(self).raft_log_.spec_base() == old(self).raft_log_.spec_base(),
            r && snap_index == 0 ==> final(self).raft_log_.spec_prefix() == old(self).raft_log_.spec_prefix(),
            r && snap_index != 0 ==> (final(self).snapterm_ == snap_term),
            r && snap_index != 0 ==> (final(self).snapidx_ == snap_index),
            r && snap_index != 0 ==> final(self).raft_log_.spec_base() == snap_index + 1,  // [Part B] (E7)
            r && snap_index != 0 ==> final(self).raft_log_.spec_prefix() == old(self).raft_log_.spec_prefix(),  // [Part B] (E7)
            r ==> (final(self).peers_ == old(self).peers_),
            r ==> (final(self).peer_sites_ == old(self).peer_sites_),
            r ==> (final(self).g_log_ == old(self).g_log_),
            r ==> (final(self).g_votes_ == old(self).g_votes_),
            r ==> (final(self).g_match_ == old(self).g_match_),
            r ==> (final(self).g_next_ == old(self).g_next_),
    {
        self.restore_saved_state(term, vote, commit, snap_index, snap_term, false, entries_rev, out)
    }

    /// Restore authenticated WAL state after membership changes. A vote remains
    /// binding for its term even when its candidate was removed or the local
    /// replica has not yet applied that candidate's newer configuration. The
    /// caller supplies the exact saved vote; this never clears or changes it.
    #[expect(clippy::too_many_arguments, reason = "Keep the same verified WAL fields as restore")]
    pub fn restore_with_membership_history(&mut self, term: u64, vote: u16, commit: u64,
                   snap_index: u64, snap_term: i64,  // [fix, F30]
                   entries_rev: Vec<RaftEntry<C>>, out: &mut CoreOutput) -> (r: bool)
        requires
            old(self).inv(),
            !old(self).gated_,
            old(self).raft_log_.spec_len() == 0,
        ensures
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            // [M12] refused: unchanged; taken: exactly the given state
            !r ==> *final(self) == *old(self),
            r ==> (final(self).current_term_ == term),
            r ==> (final(self).vote_for_ == vote),
            r ==> (final(self).commit_index_ == commit),
            r ==> (final(self).raft_log_.view() == old(self).raft_log_.view() + rev_seq(entries_rev@)),
            r ==> (forall|k: int| 0 <= k < entries_rev@.len() ==> (#[trigger] entries_rev@[k]).spec_has_value() && entries_rev@[k].spec_term() >= 1),
            r ==> (final(self).config_members_ == old(self).config_members_),
            r ==> (final(self).site_id_ == old(self).site_id_),
            r ==> (final(self).is_leader_ == old(self).is_leader_),
            r ==> (final(self).election_in_progress_ == old(self).election_in_progress_),
            r ==> (final(self).election_term_ == old(self).election_term_),
            // [fix, F30] the boundary: the recovered one, or as it was
            r && snap_index == 0 ==> (final(self).snapterm_ == old(self).snapterm_),
            r && snap_index == 0 ==> (final(self).snapidx_ == old(self).snapidx_),
            // [Part B] a restore without a boundary keeps the log's base and prefix
            r && snap_index == 0 ==> final(self).raft_log_.spec_base() == old(self).raft_log_.spec_base(),
            r && snap_index == 0 ==> final(self).raft_log_.spec_prefix() == old(self).raft_log_.spec_prefix(),
            r && snap_index != 0 ==> (final(self).snapterm_ == snap_term),
            r && snap_index != 0 ==> (final(self).snapidx_ == snap_index),
            r && snap_index != 0 ==> final(self).raft_log_.spec_base() == snap_index + 1,  // [Part B] (E7)
            r && snap_index != 0 ==> final(self).raft_log_.spec_prefix() == old(self).raft_log_.spec_prefix(),  // [Part B] (E7)
            r ==> (final(self).peers_ == old(self).peers_),
            r ==> (final(self).peer_sites_ == old(self).peer_sites_),
            r ==> (final(self).g_log_ == old(self).g_log_),
            r ==> (final(self).g_votes_ == old(self).g_votes_),
            r ==> (final(self).g_match_ == old(self).g_match_),
            r ==> (final(self).g_next_ == old(self).g_next_),
    {
        self.restore_saved_state(term, vote, commit, snap_index, snap_term, true, entries_rev, out)
    }

    #[expect(clippy::too_many_arguments, reason = "Both restore contracts pass the WAL fields and vote policy")]
    fn restore_saved_state(&mut self, term: u64, vote: u16, commit: u64,
                   snap_index: u64, snap_term: i64, historical_vote: bool,  // [fix, F30]
                   entries_rev: Vec<RaftEntry<C>>, out: &mut CoreOutput) -> (r: bool)
        requires
            old(self).inv(),
            !old(self).gated_,
            old(self).raft_log_.spec_len() == 0,
        ensures
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            // [M12] refused: unchanged; taken: exactly the given state
            !r ==> *final(self) == *old(self),
            r ==> (final(self).current_term_ == term),
            r ==> (final(self).vote_for_ == vote),
            r ==> (final(self).commit_index_ == commit),
            r ==> (final(self).raft_log_.view() == old(self).raft_log_.view() + rev_seq(entries_rev@)),
            r ==> (forall|k: int| 0 <= k < entries_rev@.len() ==> (#[trigger] entries_rev@[k]).spec_has_value() && entries_rev@[k].spec_term() >= 1),
            r ==> (final(self).config_members_ == old(self).config_members_),
            r ==> (final(self).site_id_ == old(self).site_id_),
            r ==> (final(self).is_leader_ == old(self).is_leader_),
            r ==> (final(self).election_in_progress_ == old(self).election_in_progress_),
            r ==> (final(self).election_term_ == old(self).election_term_),
            // [fix, F30] the boundary: the recovered one, or as it was
            r && snap_index == 0 ==> (final(self).snapterm_ == old(self).snapterm_),
            r && snap_index == 0 ==> (final(self).snapidx_ == old(self).snapidx_),
            // [Part B] a restore without a boundary keeps the log's base and prefix
            r && snap_index == 0 ==> final(self).raft_log_.spec_base() == old(self).raft_log_.spec_base(),
            r && snap_index == 0 ==> final(self).raft_log_.spec_prefix() == old(self).raft_log_.spec_prefix(),
            r && snap_index != 0 ==> (final(self).snapterm_ == snap_term),
            r && snap_index != 0 ==> (final(self).snapidx_ == snap_index),
            r && snap_index != 0 ==> final(self).raft_log_.spec_base() == snap_index + 1,  // [Part B] (E7)
            r && snap_index != 0 ==> final(self).raft_log_.spec_prefix() == old(self).raft_log_.spec_prefix(),  // [Part B] (E7)
            r ==> (final(self).peers_ == old(self).peers_),
            r ==> (final(self).peer_sites_ == old(self).peer_sites_),
            r ==> (final(self).g_log_ == old(self).g_log_),
            r ==> (final(self).g_votes_ == old(self).g_votes_),
            r ==> (final(self).g_match_ == old(self).g_match_),
            r ==> (final(self).g_next_ == old(self).g_next_),
    {
        // [fix, F30] a recovered snapshot's boundary replaces the core's
        // (none at setup): the log restarts after it
        let s: u64 = if snap_index != 0 { snap_index } else { self.snapidx_ };  // [fix, F30]
        let s_term: i64 = if snap_index != 0 { snap_term } else { self.snapterm_ };  // [fix, F30]
        let n: u64 = entries_rev.len() as u64;
        if term >= RAFT_INDEX_LIMIT || term < self.current_term_ {
            return false;
        }
        if s >= RAFT_INDEX_LIMIT || n >= RAFT_INDEX_LIMIT - s - 1 {
            return false;
        }
        if snap_index == 0 && self.raft_log_.base() != s + 1 {  // [fix, F30]
            return false;
        }
        // [fix, F30] a boundary never moves back, and its term is a term no
        // later than the restored one
        if snap_index != 0 && (snap_index < self.snapidx_ || s_term < 0 || s_term as u64 > term) {
            return false;
        }
        if commit < s || commit > s + n {
            return false;
        }
        if vote != RAFT_SERVER_INVALID_SITE_ID && (term == 0 || (!historical_vote && !self.is_config_member(vote))) {
            return false;
        }
        let mut prev: i64 = s_term;  // [fix, F30]
        let mut k: usize = entries_rev.len();
        while k > 0
            invariant
                out.notes() == old(out).notes(),  // [M12] P2
                k <= entries_rev@.len(),
                self.inv(),
                *self == *old(self),
                forall|j: int| k <= j < entries_rev@.len()
                    ==> (#[trigger] entries_rev@[j]).spec_has_value() && entries_rev@[j].spec_term() >= 1,
            decreases k,
        {
            k -= 1;
            let t: i64 = entries_rev[k].term();
            if !entries_rev[k].has_value() || t < 1 || t < prev || t as u64 > term {
                return false;
            }
            prev = t;
        }
        if snap_index != 0 {  // [fix, F30]
            proof {
                // the log is empty (the premise), so the reset keeps its view
                self.raft_log_.lemma_wf_bounds();
                assert(self.raft_log_.view() =~= Seq::<RaftEntry<C>>::empty());
            }
            self.snapidx_ = snap_index;  // [fix, F30]
            self.snapterm_ = snap_term;  // [fix, F30]
            self.raft_log_.reset(snap_index + 1);  // [fix, F30]
        }
        self.current_term_ = term;
        self.vote_for_ = vote;
        self.raft_log_.append_rev(entries_rev);
        self.commit_index_ = commit;
        out.push(CoreAction::apply_range(s, commit));
        true
    }

    // [fix, F25] (whole item) The snapshot the server would take now: at the
    // applied index, with its term (the boundary's when the index is the
    // boundary, else its entry's). None when nothing is applied, the index has
    // no successor, or its entry was compacted away: a term is never guessed,
    // which would forge the boundary (CreateSnapshotLocked's rule).
    pub fn snapshot_point(&self) -> (r: Option<(u64, i64)>)
        requires self.inv(),
        ensures
            r is Some ==> crate::snapshot_refinement::point(self,r.unwrap().0,r.unwrap().1),
            // [Part B] the point's term is the view's there
            self.prefix_ok() && self.snap_ok() && r is Some ==> 1 <= r.unwrap().0
                && r.unwrap().0 as int <= self.log_view().len()
                && self.log_view()[r.unwrap().0 - 1].term == r.unwrap().1 as int,
    {
        let index: u64 = self.execute_index_;
        if index == 0 || !raft_server_log_index_has_successor(index) {
            return None;
        }
        proof { self.raft_log_.lemma_wf_bounds(); }  // [Part B]
        if raft_server_snapshot_term_uses_boundary(index, self.snapidx_) {
            proof {
                if self.prefix_ok() && self.snap_ok() {  // [Part B] the prefix's last
                    crate::coupling::lemma_view_len(self);
                    assert(self.log_view()[index - 1] == self.raft_log_.spec_prefix()[index - 1]);
                }
            }
            return Some((index, self.snapterm_));
        }
        if let Some(e) = self.raft_log_.get(index) {
            proof {
                if self.prefix_ok() && self.snap_ok() {  // [Part B]
                    crate::coupling::lemma_view_at(self, index as int);
                }
            }
            return Some((index, e.term()));
        }
        None
    }

    // [fix, F25] (whole item) CreateSnapshot (E1): the shell saved the image
    // at `snapshot_point()` and steps this in the same mtx_ hold. The boundary
    // moves there and the log through it goes (through the commit index and
    // the boundary, as CompactLog clamps). Refused, changing nothing, for a
    // point that is not the core's own, or one that would move the boundary
    // back or past the commit index. Inside the verified configuration it is
    // a stutter (Part B): the view stays, the entries through the index move
    // into the log's ghost prefix (lemma_create_ginv).
    pub fn create_snapshot(&mut self, index: u64, term: i64, out: &mut CoreOutput) -> (r: bool)
        requires old(self).inv(),
        ensures
            crate::snapshot_refinement::created(old(self),final(self),index,term,r),
            // [M12] P2: a taken snapshot marks the boundary it moved, keeping the log after it
            old(out).unmarked() ==> crate::coupling::log_fold(old(self), final(self), final(out).spec_log_from(), final(out).spec_snap()),
            final(out).spec_log_from() == old(out).spec_log_from(),
            final(out).spec_persist() == old(out).spec_persist(),
            final(self).inv(),
            !r ==> *final(self) == *old(self),
            // [Part B] a stutter, inside the gate too: the view stays
            final(self).g_log_ == old(self).g_log_,
            old(self).ginv() ==> final(self).ginv(),
    {
        let ghost pre = *self;  // [Part B]
        let ghost v0 = self.log_view();  // [Part B]
        proof {  // [M12] P2: a refusal keeps all
            crate::coupling::lemma_fold_same(pre.raft_log_, pre.raft_log_, (pre.snapidx_, pre.snapterm_));
        }
        match self.snapshot_point() {
            Some((i, t)) => {
                if i != index || t != term {
                    return false;
                }
            },
            None => {
                return false;
            },
        }
        if index < self.snapidx_ || index > self.commit_index_ {
            return false;
        }
        let len: u64 = self.raft_log_.len() as u64;
        if index >= RAFT_INDEX_LIMIT || len >= RAFT_INDEX_LIMIT - index - 1 {
            return false;
        }
        self.snapidx_ = index;
        self.snapterm_ = term;
        let _removed: usize = self.raft_log_.compact_through(index);
        proof {
            // [M12] P2: the log after the boundary stays
            pre.raft_log_.lemma_wf_bounds();
            self.raft_log_.lemma_wf_bounds();
            assert(self.raft_log_.view()
                =~= pre.raft_log_.view().skip(index as int + 1 - pre.raft_log_.spec_base()));
        }
        #[cfg(verus_keep_ghost)]
        self.raft_log_.set_prefix(Ghost(v0.take(index as int)));  // [M12] Part B: the entries through index
        proof {
            if pre.ginv() {
                crate::coupling::lemma_create_ginv(&pre, self, index, term);
            }
            // [M12] P2
            crate::coupling::lemma_fold_snap(pre.raft_log_, (pre.snapidx_, pre.snapterm_), self.raft_log_,
                                             index, term, true);
        }
        out.note_snapshot(index, term, true);
        true
    }

    // [fix, F25] (whole item) Compact (E2): CompactLog's in-memory compaction,
    // clamped to the commit index and the boundary. Nothing goes inside the
    // verified configuration. No persist note: what goes, a snapshot already
    // covers. Returns how many entries went.
    pub fn compact(&mut self, up_to: u64) -> (r: u64)
        requires old(self).inv(),
        ensures
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(self).inv(),
            old(self).gated_ ==> *final(self) == *old(self),
    {
        proof {  // [M12] P2: a refusal keeps all
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        if self.gated_ {
            return 0;
        }
        let safe: u64 = raft_server_compaction_safe_index(up_to, self.commit_index_, self.snapidx_);
        if !raft_server_log_index_has_successor(safe) {
            return 0;
        }
        let len: u64 = self.raft_log_.len() as u64;
        if safe >= RAFT_INDEX_LIMIT || len >= RAFT_INDEX_LIMIT - safe - 1 {
            return 0;
        }
        let ghost pre = *self;  // [M12] P2
        let removed: u64 = self.raft_log_.compact_through(safe) as u64;  // [M12] P2: named for the proof
        proof {
            // [M12] P2: the safe index is below the base (inv), so nothing goes
            pre.raft_log_.lemma_wf_bounds();
            self.raft_log_.lemma_wf_bounds();
            assert(self.raft_log_.view() =~= pre.raft_log_.view());
            crate::coupling::lemma_fold_same(pre.raft_log_, self.raft_log_, (pre.snapidx_, pre.snapterm_));
        }
        removed  // [M12]
    }

    // [fix, F27] (whole item) RecvInstallSnapshot (E4): the leader contact an
    // InstallSnapshot makes, which OnInstallSnapshotLocked decided itself
    // before F27, in its order.
    // A stale term is answered with this server's; a term at the ceiling, an
    // impossible boundary term or an unauthoritative sender is refused (0,
    // the unavailable answer). A sender with a higher term raises it; the
    // sender becomes the known leader and this server a follower. Then the
    // snapshot is judged: one that conflicts with this server's own boundary
    // or has no successor index is refused, one at or below commit is
    // acknowledged without an install ([fix, F31] the spec's
    // acknowledgement; one past commit within the applied state, which
    // cannot occur, is refused). The reply: (the answer's term, the contact
    // accepted, install). [fix, F31] Inside the verified configuration as
    // outside it: the contact is coupled (Part B, E4), which retired
    // its earlier refusal.
    #[allow(clippy::too_many_arguments)]
    pub fn recv_install_snapshot(&mut self, term: u64, leader_site_id: u16,
                                 last_included_index: u64, last_included_term: u64,
                                 applied: u64, stopped: bool, failover: bool,
                                 out: &mut CoreOutput) -> (r: (u64, bool, bool))
        requires old(self).inv(),
        ensures
            crate::snapshot_refinement::contact(old(self),final(self),term,last_included_index,r),
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            // [Part B] the contact and its outcome, coupled inside the gate
            old(self).ginv() && old(self).gated_ && crate::coupling::snap_prefix_ok(old(self).g_inbox_@.1,
                last_included_index as int, last_included_term as int) ==> final(self).ginv(),
            old(self).ginv() && old(self).gated_ && crate::coupling::snap_prefix_ok(old(self).g_inbox_@.1,
                last_included_index as int, last_included_term as int)
                ==> crate::coupling::plain_ext(old(self).g_log_@, final(self).g_log_@),
            // what InstallSnapshot finds: a follower at the sender's term, the
            // index past commit
            r.2 ==> !final(self).is_leader_ && !final(self).election_in_progress_
                && final(self).current_term_ == term && final(self).commit_index_ < last_included_index,
    {
        let member = self.is_config_member(leader_site_id);
        self.recv_install_snapshot_from_member(term, leader_site_id, last_included_index,
            last_included_term, applied, stopped, failover, member, out)
    }

    // The host's reconfiguration protocol can authenticate a leader that this
    // replica has not learned yet. The fixed-membership refinement applies
    // exactly when that classification agrees with the fixed configuration.
    #[allow(clippy::too_many_arguments)]
    pub fn recv_install_snapshot_from_member(&mut self, term: u64, leader_site_id: u16,
                                 last_included_index: u64, last_included_term: u64,
                                 applied: u64, stopped: bool, failover: bool,
                                 member: bool, out: &mut CoreOutput) -> (r: (u64, bool, bool))
        requires old(self).inv(),
        ensures
            crate::snapshot_refinement::contact(old(self),final(self),term,last_included_index,r),
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            // [Part B] the contact and its outcome, coupled inside the gate
            old(self).ginv() && old(self).gated_ && member == old(self).config_members_@.contains(leader_site_id) && crate::coupling::snap_prefix_ok(old(self).g_inbox_@.1,
                last_included_index as int, last_included_term as int) ==> final(self).ginv(),
            old(self).ginv() && old(self).gated_ && member == old(self).config_members_@.contains(leader_site_id) && crate::coupling::snap_prefix_ok(old(self).g_inbox_@.1,
                last_included_index as int, last_included_term as int)
                ==> crate::coupling::plain_ext(old(self).g_log_@, final(self).g_log_@),
            // what InstallSnapshot finds: a follower at the sender's term, the
            // index past commit
            r.2 ==> !final(self).is_leader_ && !final(self).election_in_progress_
                && final(self).current_term_ == term && final(self).commit_index_ < last_included_index,
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        let ghost pre = *self;  // [Part B]
        let ghost src: int = pre.g_inbox_@.0;  // [Part B]
        let ghost m = glr::protocol::Raft::types::LRaftMessage::Snapshot {  // [Part B]
            term: term as int, index: last_included_index as int,
            snap_term: last_included_term as int, prefix: pre.g_inbox_@.1,
        };
        let ghost on = pre.ginv() && pre.gated_ && member == pre.config_members_@.contains(leader_site_id) && crate::coupling::snap_prefix_ok(pre.g_inbox_@.1,
            last_included_index as int, last_included_term as int);  // [Part B]
        proof { crate::coupling::lemma_ext_refl(pre.g_log_@); }  // [Part B]
        // Edge case 1: a stale term is rejected.
        if term < self.current_term_ {
            out.log(RAFT_LOG_INFO,
                "[INSTALL-SNAPSHOT] Site {}: Rejecting InstallSnapshot from leader {} (leader_term={} < my_term={})",
                &[(self.site_id_).arg(),
                 (leader_site_id).arg(),
                 (term).arg(),
                 (self.current_term_).arg()]);
            proof {
                // [Part B] the stale answer: the follower's term, shared
                if on {
                    self.g_log_@ = crate::coupling::stale_log(pre.g_log_@, src, pre.current_term_ as int);
                    crate::coupling::lemma_stale_log(pre.g_log_@, pre.c_view(), src);
                    crate::coupling::lemma_same_fields_ginv(&pre, self);
                }
            }
            return (self.current_term_, false, false);
        }
        // A term at the index ceiling could never be left.
        if term >= RAFT_INDEX_LIMIT {
            out.log(RAFT_LOG_ERROR,
                "[INSTALL-SNAPSHOT] Site {}: Rejecting term {} from leader {} at or above the term ceiling",
                &[(self.site_id_).arg(),
                 (term).arg(),
                 (leader_site_id).arg()]);
            return (0, false, false);
        }
        // A leader cannot have committed an entry from a term that has not
        // happened yet: a malformed boundary, not usable leader evidence.
        if !raft_server_snapshot_term_is_valid(last_included_term, term) {
            out.log(RAFT_LOG_ERROR,
                "[INSTALL-SNAPSHOT] Site {}: Rejecting impossible snapshot boundary term {} from leader {} in term {}",
                &[(self.site_id_).arg(),
                 (last_included_term).arg(),
                 (leader_site_id).arg(),
                 (term).arg()]);
            return (0, false, false);
        }
        let sender_is_current_voter: bool = leader_site_id != RAFT_SERVER_INVALID_SITE_ID
            && leader_site_id != self.site_id_
            && member;
        let leader_has_higher_term: bool =
            raft_server_observed_higher_term(term, self.current_term_);
        let sender_is_self: bool = leader_site_id == self.site_id_;
        let has_known_leader: bool = self.current_leader_id_ != RAFT_SERVER_INVALID_SITE_ID;
        let known_leader_matches_sender: bool = self.current_leader_id_ == leader_site_id;
        if !sender_is_current_voter
            || !raft_server_leader_rpc_sender_is_authoritative(
                leader_has_higher_term, self.is_leader_, sender_is_self, has_known_leader,
                known_leader_matches_sender)
        {
            out.log(RAFT_LOG_WARN,
                "[INSTALL-SNAPSHOT] Site {} rejected unauthoritative leader {} in term {} (local_term={} leader={} known_leader={} voter={})",
                &[(self.site_id_).arg(),
                 (leader_site_id).arg(),
                 (term).arg(),
                 (self.current_term_).arg(),
                 (self.is_leader_).arg(),
                 (self.current_leader_id_).arg(),
                 (sender_is_current_voter).arg()]);
            return (0, false, false);
        }
        // Edge case 2: a higher or equal term is accepted as a legitimate
        // leader. The raise first (F20's), then the sender's identity before
        // the role change a leader-change callback observes.
        if leader_has_higher_term {
            out.log(RAFT_LOG_INFO,
                "[INSTALL-SNAPSHOT] Site {}: Leader {} has higher term ({} > {}) - updating",
                &[(self.site_id_).arg(),
                 (leader_site_id).arg(),
                 (term).arg(),
                 (self.current_term_).arg()]);
            self.observe_term(term, stopped, failover, out);
        }
        self.current_leader_id_ = raft_server_leader_hint_after_transition(
            false, true, self.site_id_, leader_site_id);
        if self.is_leader_ {
            self.step_down(stopped, failover, out);
        } else {
            self.set_is_leader(false, stopped, failover, out);
        }
        self.req_voting_ = false;
        self.election_in_progress_ = false;
        let reply_term: u64 = self.current_term_;

        // A current-term leader may retry a snapshot after this follower has
        // already committed through its boundary: acknowledged, rolling
        // nothing back. [Part B] Covered means at or below commit (the
        // spec's ack, W1); a boundary past commit but at or below what the
        // state machine holds cannot occur (both stay at or below commit)
        // and is refused, not acknowledged.
        let mut local_progress_index: u64 = self.execute_index_;
        if applied > local_progress_index {
            local_progress_index = applied;
        }
        let mut result: (u64, bool, bool) = (reply_term, true, true);
        if last_included_index == self.snapidx_ && self.snapidx_ != 0
            && last_included_term != self.snapterm_ as u64
        {
            out.log(RAFT_LOG_ERROR,
                "[INSTALL-SNAPSHOT] Site {}: rejecting snapshot boundary ({}, {}) that conflicts with local snapshot ({}, {})",
                &[(self.site_id_).arg(),
                 (last_included_index).arg(),
                 (last_included_term).arg(),
                 (self.snapidx_).arg(),
                 (self.snapterm_).arg()]);
            result = (0, true, false);
        } else if last_included_index <= self.commit_index_ {
            out.log(RAFT_LOG_INFO,
                "[INSTALL-SNAPSHOT] Site {}: Snapshot index {} is already covered (commit={} execute={} applied={} snapidx={}); acknowledging no-op",
                &[(self.site_id_).arg(),
                 (last_included_index).arg(),
                 (self.commit_index_).arg(),
                 (self.execute_index_).arg(),
                 (applied).arg(),
                 (self.snapidx_).arg()]);
            result = (reply_term, true, false);
        } else if last_included_index <= local_progress_index {
            out.log(RAFT_LOG_ERROR,
                "[INSTALL-SNAPSHOT] Site {}: Snapshot index {} is past commit {} but within the applied state (execute={} applied={}); refusing",
                &[(self.site_id_).arg(),
                 (last_included_index).arg(),
                 (self.commit_index_).arg(),
                 (self.execute_index_).arg(),
                 (applied).arg()]);
            result = (0, true, false);
        } else if !raft_server_log_index_has_successor(last_included_index) {
            // The log's base requires S + 1: reject rather than wrap.
            out.log(RAFT_LOG_ERROR,
                "[INSTALL-SNAPSHOT] Site {}: Cannot install terminal snapshot index {}; no successor index is representable",
                &[(self.site_id_).arg(),
                 (last_included_index).arg()]);
            result = (0, true, false);
        }
        proof {
            // [Part B] the contact (StepDown, StepAside or nothing), then the
            // declined install when the commit covers the boundary
            if on {
                let raised = leader_has_higher_term;
                let aside = !raised && pre.role_view() is Candidate;
                let ack = result.1 && !result.2 && result.0 != 0;
                if ack {
                    self.g_log_@ = crate::coupling::ack_log(pre.g_log_@, src, m, raised, aside, pre.my_rank());
                } else {
                    self.g_log_@ = crate::coupling::contact_log(pre.g_log_@, src, m, raised, aside);
                }
                self.g_votes_@ = if raised || aside { Set::<int>::empty() } else { pre.g_votes_@ };
                crate::coupling::lemma_e4(&pre, self, src, m, raised, ack);
            }
        }
        result
    }

    // [fix, F27] (whole item) InstallSnapshot (E5): the snapshot the shell's
    // payload kernel just loaded, in the mtx_ hold of the RecvInstallSnapshot
    // that admitted it. The boundary moves to it and so does commit; the log
    // after it stays when this server holds the boundary entry, with a value
    // and the snapshot's term (Figure 13), and goes otherwise. The note
    // carries the boundary and the hard state: the install's outcome as one
    // record. Refused, changing nothing, where no admitted
    // install reaches: [fix, F31] while leading or campaigning, a
    // boundary at or below commit or at the index limit, a term above the
    // current one, or a kept log too long to index. The reply: (taken, kept).
    pub fn install_snapshot(&mut self, index: u64, term: u64,
                            out: &mut CoreOutput) -> (r: (bool, bool))
        requires old(self).inv(),
        ensures
            crate::snapshot_refinement::installed(old(self),final(self),index,term,r.0,r.1),
            // [M12] P2: an install marks the boundary it moved, the log after it kept or dropped
            old(out).unmarked() ==> crate::coupling::log_fold(old(self), final(self), final(out).spec_log_from(), final(out).spec_snap()),
            final(out).spec_log_from() == old(out).spec_log_from(),
            final(out).spec_persist() == old(out).spec_persist(),
            final(self).inv(),
            !r.0 ==> *final(self) == *old(self),
            // [Part B] coupled inside the gate: the install in its own Recv group
            old(self).ginv() && old(self).gated_
                && crate::coupling::snap_prefix_ok(old(self).g_inbox_@.1, index as int, term as int)
                ==> final(self).ginv(),
            old(self).ginv() && old(self).gated_
                && crate::coupling::snap_prefix_ok(old(self).g_inbox_@.1, index as int, term as int)
                ==> crate::coupling::plain_ext(old(self).g_log_@, final(self).g_log_@),
    {
        let ghost pre = *self;  // [Part B]
        let ghost v0 = self.log_view();  // [Part B]
        let ghost src: int = pre.g_inbox_@.0;  // [Part B]
        let ghost m = glr::protocol::Raft::types::LRaftMessage::Snapshot {  // [Part B]
            term: pre.current_term_ as int, index: index as int, snap_term: term as int,
            prefix: pre.g_inbox_@.1,
        };
        let ghost on = pre.ginv() && pre.gated_
            && crate::coupling::snap_prefix_ok(pre.g_inbox_@.1, index as int, term as int);  // [Part B]
        proof { crate::coupling::lemma_ext_refl(pre.g_log_@); }  // [Part B]
        proof {  // [M12] P2: a refusal keeps all
            crate::coupling::lemma_fold_same(pre.raft_log_, pre.raft_log_, (pre.snapidx_, pre.snapterm_));
        }
        // [Part B] a campaign open here is a contact E4 did not make
        if self.is_leader_ || self.election_in_progress_ || index <= self.commit_index_
            || index >= RAFT_INDEX_LIMIT || term > self.current_term_
        {
            return (false, false);
        }
        proof { self.raft_log_.lemma_wf_bounds(); }  // [Part B]
        let mut has_boundary: bool = false;
        let mut local_boundary_term: u64 = 0;
        if let Some(e) = self.raft_log_.get(index) {
            proof {
                if on { crate::coupling::lemma_view_at(self, index as int); }  // [Part B]
            }
            if e.has_value() {  // [move, M6]
                has_boundary = true;
                local_boundary_term = e.term() as u64;
            }
        }
        let retain: bool =
            raft_server_snapshot_boundary_matches(has_boundary, local_boundary_term, term);
        proof {
            // [Part B] the boundary the spec reads: the view's entry at the index
            if on {
                crate::coupling::lemma_view_len(self);
                assert(retain == (index as int <= v0.len() && v0[index - 1].term == term as int));
            }
        }
        let len: u64 = self.raft_log_.len() as u64;
        if retain && len >= RAFT_INDEX_LIMIT - index - 1 {
            return (false, false);
        }
        self.snapidx_ = index;
        self.snapterm_ = term as i64;
        if retain {
            self.raft_log_.compact_through(index);
            proof {
                // [M12] P2: the log after the boundary stays
                pre.raft_log_.lemma_wf_bounds();
                self.raft_log_.lemma_wf_bounds();
                assert(self.raft_log_.view()
                    =~= pre.raft_log_.view().skip(index as int + 1 - pre.raft_log_.spec_base()));
            }
        } else {
            self.raft_log_.reset(index + 1);
        }
        #[cfg(verus_keep_ghost)]
        self.raft_log_.set_prefix(Ghost(if retain { v0.take(index as int) } else { pre.g_inbox_@.1 }));  // [M12] Part B
        self.commit_index_ = index;
        proof {
            if on {  // [Part B]
                self.g_log_@ = crate::coupling::install_log(pre.g_log_@, src, m, retain, pre.my_rank());
                crate::coupling::lemma_e5(&pre, self, src, m, retain);
            }
            // [M12] P2
            crate::coupling::lemma_fold_snap(pre.raft_log_, (pre.snapidx_, pre.snapterm_), self.raft_log_,
                                             index, term as i64, retain);
        }
        out.note_snapshot(index, term as i64, retain);
        (true, retain)
    }

    // [fix, F28] (whole item) RecvSnapshotReply (E6): an InstallSnapshot's
    // reply, which InstallSnapshotReplyAcceptedLocked decided itself before
    // F28. A higher term deposes this server (F20's raise, now
    // inside this step). Otherwise the follower is credited through the
    // snapshot only while the reply still belongs to this leadership and
    // this follower -- the term it was sent in is the current one, this
    // server still leads, the index is within its log, the ordinal still
    // names the site -- the runtime checks F9 makes of an append reply.
    // [fix, F31] Inside the verified configuration as outside it.
    // The reply: whether the follower was credited.
    #[allow(clippy::too_many_arguments)]
    pub fn on_snapshot_reply(&mut self, ord: usize, site_id: u16, snap_last_idx: u64,
                             send_term: u64, follower_term: u64, stopped: bool,
                             failover: bool, out: &mut CoreOutput) -> (r: bool)
        requires old(self).inv(),
        ensures
            follower_term>=send_term ==> crate::response_refinement::reply_effect(old(self),final(self),site_id,follower_term,snap_last_idx,r),
            r ==> snap_last_idx as int<=old(self).raft_log_.spec_last_index(),
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            // [Part B] the reply the follower sent (snap_reply_msg): a higher
            // term deposes this server, a credit is HandleAppendResponse
            old(self).ginv() && old(self).gated_ && follower_term >= send_term ==> final(self).ginv(),
            old(self).ginv() && old(self).gated_ && follower_term >= send_term
                ==> crate::coupling::reply_log_ok(final(self).g_log_@, old(self).g_log_@,
                        crate::coupling::rank(old(self).config_members_@, site_id),
                        crate::coupling::snap_reply_msg(old(self).config_members_@, site_id, send_term,
                            follower_term, snap_last_idx),
                        old(self).g_match_@, old(self).g_next_@),
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        let ghost pre = *self;  // [Part B]
        let ghost on = pre.ginv() && pre.gated_ && follower_term >= send_term;  // [Part B]
        let ghost f = crate::coupling::rank(pre.config_members_@, site_id);  // [Part B]
        let ghost m = crate::coupling::snap_reply_msg(pre.config_members_@, site_id, send_term,
            follower_term, snap_last_idx);  // [Part B]
        if follower_term >= RAFT_INDEX_LIMIT {
            return false;
        }
        if raft_server_observed_higher_term(follower_term, self.current_term_) {
            out.log(RAFT_LOG_INFO,
                "[HEARTBEAT-SNAPSHOT] Site {}: Follower {} has higher term {} > {}, stepping down",
                &[(self.site_id_).arg(),
                 (site_id).arg(),
                 (follower_term).arg(),
                 (self.current_term_).arg()]);
            self.observe_term(follower_term, stopped, failover, out);
            proof {
                if on {  // [Part B] Recv, then StepDown
                    self.g_log_@ = crate::coupling::step_down_seg(
                        pre.g_log_@.push(glr::protocol::Raft::ghost_log::Entry::Recv(f, m)), follower_term as int);
                    self.g_votes_@ = Set::<int>::empty();
                    crate::coupling::lemma_recv_step_down(&pre, self, f, m);
                }
            }
            return false;
        }
        if self.current_term_ != send_term {
            out.log(RAFT_LOG_INFO,
                "[HEARTBEAT-SNAPSHOT] Site {}: Term changed since snapshot send, ignoring response",
                &[(self.site_id_).arg()]);
            return false;
        }
        if !self.is_leader_ || snap_last_idx > self.raft_log_.last_index()
            || ord >= self.peer_sites_.len() || self.peer_sites_[ord] != site_id
        {
            return false;
        }
        let has_successor: bool = raft_server_log_index_has_successor(snap_last_idx);
        let next_index: u64 = if has_successor {
            raft_server_follower_next_index(snap_last_idx)
        } else {
            snap_last_idx
        };
        self.peers_.accept_through(ord, snap_last_idx, has_successor, next_index);
        proof {
            // [Part B] the install's success: HandleAppendResponse when it
            // moves the spec's match, else a stutter
            if on {
                self.raft_log_.lemma_wf_bounds();
                if snap_last_idx as int > crate::coupling::match_of(pre.g_match_@, f) {
                    self.g_log_@ = crate::coupling::har_log(pre.g_log_@, f, follower_term as int,
                        snap_last_idx as int, pre.g_match_@, pre.g_next_@);
                    self.g_match_@ = pre.g_match_@.insert(f as u64, snap_last_idx);
                    self.g_next_@ = pre.g_next_@.insert(f as u64,
                        glr::protocol::Raft::raft::u64_inc(snap_last_idx));
                    crate::coupling::lemma_har_ginv(&pre, self, ord as int, follower_term, snap_last_idx);
                } else {
                    crate::coupling::lemma_reply_stutter(&pre, self, true, ord as int, snap_last_idx);
                }
            }
        }
        out.log(RAFT_LOG_INFO,
            "[HEARTBEAT-SNAPSHOT] Site {}: Updated follower {}: next_index={} match_index={}",
            &[(self.site_id_).arg(),
             (site_id).arg(),
             (self.peers_.next_index(ord)).arg(),
             (self.peers_.match_index(ord)).arg()]);
        true
    }

    // [move, M1] RaftServerBase::LogTermChange's body (a log line), so a core
    // event can report its term changes itself.
    pub fn log_term_change(&self, reason: &'static str, old_term: u64,
                           new_term: u64, source: u16,
                           out: &mut CoreOutput)  // [move, M7]
        ensures final(out).notes() == old(out).notes(),  // [M12] P2
    {
        if old_term == new_term {
            return;
        }
        if source != RAFT_SERVER_INVALID_SITE_ID {
            out.log(RAFT_LOG_INFO,
                "[RAFT-TERM] server {} term {} -> {} ({}, source_site={})",
                &[(self.site_id_).arg(),
                 (old_term).arg(),
                 (new_term).arg(),
                 (reason).arg(),
                 (source).arg()]);
        } else {
            out.log(RAFT_LOG_INFO,
                "[RAFT-TERM] server {} term {} -> {} ({})",
                &[(self.site_id_).arg(),
                 (old_term).arg(),
                 (new_term).arg(),
                 (reason).arg()]);
        }
    }

    // [move, M1] RaftServerBase::ElectionLastLogTermLocked: the term of the
    // last log entry, or the snapshot boundary term when the log has been
    // compacted past it. The caller holds mtx_.
    pub fn election_last_log_term(&self) -> (r: i64)
        requires self.inv(),
        ensures
            r as int == crate::membership_coupling::native_last_term(self),
            // [M12] under the gate: the last entry's term, or the boundary's
            // when the log is empty
            self.raft_log_.wf() && self.prefix_ok() && self.snap_ok()
                ==> r as int == crate::coupling::last_term_of(self),
    {
        proof { self.raft_log_.lemma_wf_bounds(); }
        let last_index: u64 = self.raft_log_.last_index();
        runtime_assert(last_index >= self.snapidx_);  // [move, M10]
        if raft_server_election_last_log_uses_snapshot(
            last_index, self.snapidx_)
        {
            proof {
                // [Part B] the live log is empty: the view is the prefix,
                // whose last term is the boundary's
                if self.raft_log_.wf() && self.prefix_ok() && self.snap_ok() {
                    crate::coupling::lemma_view_len(self);
                    if self.snapidx_ > 0 {
                        assert(self.log_view() =~= self.raft_log_.spec_prefix());
                    }
                }
            }
            return self.snapterm_;
        }
        proof {
            if self.raft_log_.wf() && self.prefix_ok() && self.snap_ok() {  // [Part B]
                crate::coupling::lemma_view_at(self, last_index as int);
            }
        }
        // The C++ went through FindRaftInstance, which flattened the Option
        // to a raw pointer and then verified it non-null. Asking the log
        // directly is the same lookup with the check kept.
        let last_log = self.raft_log_.get(last_index);
        runtime_assert(last_log.is_some());  // [move, M10]
        last_log.unwrap().term()
    }

    // [move, M5] RaftServerBase::doVote, a core call: the caller
    // (raft_on_request_vote) holds mtx_. `election_debug` is the shell's
    // raft_election_debug_enabled(), `stopped` and `failover` its stop_ and
    // failover_.
    //
    // Records one RequestVote decision. The reply is written through two
    // out-params because that is what the srpc service layer's handler owns:
    // ballot_t* and bool_t*, which are int64_t and int8_t.
    #[allow(clippy::too_many_arguments)]
    pub fn do_vote(&mut self, lst_log_idx: u64, lst_log_term: i64,
                   can_id: u16, can_term: i64, reply_term: &mut i64,
                   vote_granted: &mut i8, vote: bool, stopped: bool,
                   failover: bool, election_debug: bool,
                   out: &mut CoreOutput)
        requires
            old(self).inv(),
            // the host contract: a term off the wire is below the ceiling
            (can_term as int) < raft_index_limit(),
        ensures
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            // [M12] a higher term first (the term, no vote, a follower with
            // no campaign), then the vote; the answer is the term it ends
            // at, and the decision
            *final(reply_term) as int == final(self).current_term_ as int,
            (*final(vote_granted) != 0) == vote,
            raft_server_signed_term_is_newer(can_term, old(self).current_term_) ==> {
                &&& final(self).current_term_ as int == can_term as int
                &&& !final(self).is_leader_
                &&& !final(self).election_in_progress_
            },
            !raft_server_signed_term_is_newer(can_term, old(self).current_term_) ==> {
                &&& final(self).current_term_ == old(self).current_term_
                &&& final(self).election_in_progress_ == old(self).election_in_progress_
                &&& (vote ==> !final(self).is_leader_)
                &&& (!vote ==> final(self).is_leader_ == old(self).is_leader_)
            },
            final(self).vote_for_ == (if vote { can_id }
                else if raft_server_signed_term_is_newer(can_term, old(self).current_term_) { RAFT_SERVER_INVALID_SITE_ID }
                else { old(self).vote_for_ }),
            final(self).election_term_ == old(self).election_term_,
            final(self).raft_log_ == old(self).raft_log_,
            final(self).commit_index_ == old(self).commit_index_,
            final(self).config_members_ == old(self).config_members_,
            final(self).site_id_ == old(self).site_id_,
            final(self).snapterm_ == old(self).snapterm_,
            final(self).snapidx_ == old(self).snapidx_,  // [Part B]
            final(self).gated_ == old(self).gated_,
            final(self).g_log_ == old(self).g_log_,
            final(self).g_votes_ == old(self).g_votes_,
            final(self).g_match_ == old(self).g_match_,
            final(self).g_next_ == old(self).g_next_,
            final(self).peers_ == old(self).peers_,
            final(self).peer_sites_ == old(self).peer_sites_,
    {
        *vote_granted = vote as i8;
        *reply_term = self.current_term_ as i64;

        // Was #ifdef RAFT_LEADER_ELECTION_DEBUG. The preprocessor has no DSL
        // spelling, so the switch is a branch on a constant the compiler
        // folds -- the same treatment raft_batch_optimization_enabled gets.
        if election_debug {
            out.log(RAFT_LOG_INFO,
                "[RAFT_VOTE] server {} (loc {}) vote={} candidate={} can_term={} cur_term={} prev_vote_for={} is_leader={} lst_idx={} lst_term={}",
                &[(self.site_id_).arg(),
                 (self.loc_id_).arg(),
                 (vote).arg(),
                 (can_id).arg(),
                 (can_term).arg(),
                 (self.current_term_).arg(),
                 (self.vote_for_).arg(),
                 (self.is_leader_).arg(),
                 (lst_log_idx).arg(),
                 (lst_log_term).arg()]);
        }

        if raft_server_signed_term_is_newer(can_term,
                                            self.current_term_) {
            let prev_term: u64 = self.current_term_;
            let was_leader: bool = self.is_leader_;
            // A RequestVote proves only that a candidate exists, not that
            // Raft has elected it. Do not keep advertising the previous
            // epoch's leader while processing the higher-term request.
            self.current_leader_id_ =
                raft_server_leader_hint_after_transition(false, false,
                                                         self.site_id_,
                                                         can_id);
            self.current_term_ = can_term as u64;
            // Reset the vote when advancing to a new term.
            self.vote_for_ = RAFT_SERVER_INVALID_SITE_ID;

            // A higher term is stable state even when this RequestVote is
            // denied.
            if was_leader {
                self.step_down(stopped, failover, out);  // [move, M3]
            } else {
                self.set_is_leader(false, stopped, failover, out);  // [move, M3]
            }
            self.req_voting_ = false;
            self.election_in_progress_ = false;

            // Publish the newly observed term, never the pre-transition one.
            *reply_term = self.current_term_ as i64;
            self.log_term_change("vote request carried newer term", prev_term,
                               self.current_term_, can_id, out);  // [move, M7]
        }

        if vote {
            self.set_is_leader(false, stopped, failover, out);  // [move, M3]
            self.vote_for_ = can_id;
            if election_debug {
                out.log(RAFT_LOG_INFO,
                    "[RAFT_VOTE] server {} recorded vote_for={} at term={}",
                    &[(self.site_id_).arg(),
                     (self.vote_for_).arg(),
                     (self.current_term_).arg()]);
            }
            // doVote runs only from OnRequestVote, which holds mtx_.
            out.push(CoreAction::reset_election(TimerResetReason::GRANTED_VOTE));  // [move, M3]
        }
    }

    // [move, M5] RequestVoteImpl's first critical section as a core call: the
    // campaign's admission and its start. The caller holds mtx_ and passes
    // stop_ and the clock (`now`, read where the timer check read it).
    // `started_` is false when the campaign does not start.
    pub fn start_election(&mut self, timer_guarded: bool,
                          expected_generation: u64, now: u64, stopped: bool,
                          out: &mut CoreOutput) -> (r: CampaignStart)
        requires
            old(self).inv(),
            // the host contract: the next term is below the ceiling
            (old(self).current_term_ as int) + 1 < raft_index_limit(),
        ensures
            crate::election_refinement::started(old(self),final(self),r),
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            // [M12] a campaign that starts is LTimeout, broadcasting r's
            // RequestVote; one that does not is unseen by the spec
            old(self).ginv() && old(self).gated_ ==> {
                &&& final(self).ginv()
                &&& final(self).g_log_@ == (if r.started_ {
                        crate::coupling::timeout_log(old(self).g_log_@, old(self).my_rank(),
                            crate::coupling::campaign_msg(old(self).my_rank(), r))
                    } else {
                        old(self).g_log_@
                    })
            },
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        let ghost pre = *self;
        let mut campaign: CampaignStart = CampaignStart::not_started();
        if stopped {
            self.req_voting_ = false;
            return campaign;
        }
        // This is the sole campaign admission point. Entrants can overlap
        // while one of them is yielding, so a caller must NOT reserve
        // req_voting_ before entering this critical section.
        if !raft_server_campaign_can_start(self.is_leader_,
                                           self.election_in_progress_)
        {
            return campaign;
        }
        if timer_guarded {
            // [move, M10] `now` is read before mtx_, so a reset in between
            // can leave it below last_heartbeat_time_; release builds always
            // wrapped this, and the generation check below then refuses the
            // campaign. wrapping_sub says so: the same machine operation.
            let elapsed: u64 = now.wrapping_sub(self.last_heartbeat_time_);
            if !raft_server_timer_campaign_is_current(
                self.is_leader_, expected_generation,
                self.election_timer_generation_, elapsed,
                self.election_timeout_us_)
            {
                return campaign;
            }
        }

        // A campaign owns a fresh, latched timeout. If it loses without
        // hearing from a leader, the next campaign waits out this whole
        // interval instead of reusing the already-expired deadline.
        out.push(CoreAction::reset_election(TimerResetReason::STARTING_CAMPAIGN));
        campaign.prev_term_ = self.current_term_;
        campaign.prev_vote_for_ = self.vote_for_;
        let prev_local_term: u64 = self.current_term_;
        self.current_term_ += 1;
        // Vote for ourselves.
        self.vote_for_ = self.site_id_;
        // A candidate has no elected-leader evidence in its new term; in
        // particular it must not redirect clients to the leader of the term
        // it just left.
        self.current_leader_id_ = raft_server_leader_hint_after_transition(
            false, false, self.site_id_, self.current_leader_id_);

        // Publish ownership of req_voting_ and the election term before
        // broadcasting, so no second caller can campaign concurrently.
        self.election_in_progress_ = true;
        // election_term_ is ballot_t (int64_t) and current_term_ is
        // uint64_t; the C++ assigned across that implicitly.
        self.election_term_ = self.current_term_ as i64;
        self.req_voting_ = true;
        campaign.term_ = self.current_term_;

        let now_term: u64 = self.current_term_;
        self.log_term_change("starting election", prev_local_term, now_term,
                             RAFT_SERVER_INVALID_SITE_ID, out);  // [move, M7]
        campaign.lst_idx_ = self.raft_log_.last_index();
        campaign.lst_term_ = self.election_last_log_term();
        campaign.started_ = true;
        proof {
            if pre.ginv() && pre.gated_ {
                self.g_log_@ = crate::coupling::timeout_log(pre.g_log_@, pre.my_rank(),
                    crate::coupling::campaign_msg(pre.my_rank(), campaign));
                self.g_votes_@ = Set::<int>::empty().insert(pre.my_rank());
                crate::coupling::lemma_timeout_ginv(&pre, self, campaign);
            }
        }
        campaign
    }

    // [move, M5] RequestVoteImpl's second critical section as a core call:
    // the campaign settled from the replies its wait gathered, counted here
    // (VoteSet). The caller holds mtx_ and passes what the shell holds:
    // stop_, looping_, failover_, raft_election_debug_enabled(), and the
    // lane's quorum size and timeout.
    #[allow(clippy::too_many_arguments)]
    pub fn election_settle(&mut self, term: u64, loc_id: u32, voters: &[u16],
                           granted: &[bool], reply_terms: &[i64],
                           n_total: u64, timed_out: bool, stopped: bool,
                           looping: bool, failover: bool,
                           election_debug: bool,
                           out: &mut CoreOutput) -> bool
        requires
            old(self).inv(),
            voters@.len() == granted@.len(),
            voters@.len() == reply_terms@.len(),
            // the host contract: a reply's term is below the ceiling
            forall|k: int| 0 <= k < reply_terms@.len() ==> (#[trigger] reply_terms@[k] as int) < raft_index_limit(),
        ensures
            failover ==> crate::election_refinement::settled(old(self),final(self),voters@,granted@,reply_terms@,term,n_total),
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            // [M12] the settlement's segments: each granted reply and a yes
            // quorum's BecomeLeader, a higher reply term's StepDown, a lost
            // campaign's StepAside; no sends, and every receive one of the
            // replies handed in (coupling.rs, "A campaign settled")
            old(self).ginv() && old(self).gated_ && failover
                && crate::coupling::settle_inputs_ok(old(self), voters@, granted@, reply_terms@,
                    term, n_total) ==> {
                &&& final(self).ginv()
                &&& crate::coupling::plain_ext(old(self).g_log_@, final(self).g_log_@)  // [M12] persistence
                &&& old(self).g_log_@.is_prefix_of(final(self).g_log_@)
                &&& crate::coupling::settle_entries_ok(final(self).g_log_@, old(self).g_log_@.len() as int,
                        old(self).config_members_@, voters@, granted@, reply_terms@)
            },
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        let ghost pre = *self;
        proof { crate::coupling::lemma_ext_all::<C>(pre.g_log_@); }  // [M12] persistence
        let ghost on = pre.ginv() && pre.gated_ && failover
            && crate::coupling::settle_inputs_ok(&pre, voters@, granted@, reply_terms@, term, n_total);
        if stopped {
            self.election_in_progress_ = false;
            self.req_voting_ = false;
            proof {
                if on {
                    if pre.role_view() is Candidate {
                        self.g_log_@ = crate::coupling::step_aside_log(pre.g_log_@);
                        self.g_votes_@ = Set::<int>::empty();
                    }
                    crate::coupling::lemma_settle_aside(&pre, self, voters@, granted@, reply_terms@);
                }
            }
            return false;
        }
        // A higher term dominates every outcome, TIMEOUT and a concurrently
        // completed YES quorum included. FeedResponse publishes that maximum
        // before its wakeup, so it is snapshotted only now, after Raft state
        // has been reacquired.
        // [move, M5] The tally, counted here from the campaign's replies
        // rather than read out of the lane's quorum object.
        let mut votes: VoteSet = VoteSet::new();
        // [M12] the voters counted yes
        let ghost mut yes_set: Set<u16> = Set::<u16>::empty();
        let mut r: usize = 0;
        while r < voters.len()
            invariant
                out.notes() == old(out).notes(),  // [M12] P2
                r <= voters@.len(),
                voters@.len() == granted@.len(),
                voters@.len() == reply_terms@.len(),
                votes.wf(),
                votes.spec_highest_term() < raft_index_limit(),
                forall|k: int| 0 <= k < reply_terms@.len() ==> (#[trigger] reply_terms@[k] as int) < raft_index_limit(),
                // [M12] the yes count is the yes voters', each fed granted;
                // the highest term is a reply's (or none yet)
                votes.spec_yes_count() == yes_set.len(),
                forall|x: u16| #[trigger] yes_set.contains(x) ==> votes.spec_has(x),
                forall|x: u16| #[trigger] yes_set.contains(x)
                    ==> exists|k: int| 0 <= k < r && voters@[k] == x && granted@[k],
                votes.spec_highest_term() == 0
                    || exists|k: int| 0 <= k < r && reply_terms@[k] == votes.spec_highest_term(),
            decreases voters@.len() - r,
        {
            proof {
                if !votes.spec_has(voters@[r as int]) && granted@[r as int] {
                    yes_set = yes_set.insert(voters@[r as int]);
                }
            }
            votes.feed(voters[r], granted[r], reply_terms[r]);
            r += 1;
        }
        let outcome: VoteOutcome = votes.outcome(n_total, timed_out);
        let observed_response_term: i64 = outcome.term_;
        let completion_action: i32 = raft_server_election_completion_action(
            self.election_in_progress_,
            self.election_term_ as u64, term, self.current_term_,
            observed_response_term);

        if completion_action == ElectionCompletionAction::ADVANCE_HIGHER_TERM as i32 {
            let previous_term: u64 = self.current_term_;
            self.current_term_ = observed_response_term as u64;
            self.vote_for_ = RAFT_SERVER_INVALID_SITE_ID;
            self.current_leader_id_ =
                raft_server_leader_hint_after_transition(
                    false, false, self.site_id_, self.current_leader_id_);

            if self.is_leader_ {
                self.step_down(stopped, failover, out);  // [move, M3]
            } else {
                self.set_is_leader(false, stopped, failover, out);  // [move, M3]
            }
            self.election_in_progress_ = false;
            self.req_voting_ = false;

            self.log_term_change("observed higher term from RequestVote replies",
                               previous_term, self.current_term_,
                               RAFT_SERVER_INVALID_SITE_ID, out);  // [move, M7]
            proof {
                if on {
                    // the reply that carried the highest term
                    let k = choose|k: int| 0 <= k < reply_terms@.len()
                        && reply_terms@[k] == observed_response_term;
                    self.g_log_@ = crate::coupling::settle_step_down_log(pre.g_log_@,
                        pre.config_members_@, voters@[k], granted@[k], reply_terms@[k]);
                    self.g_votes_@ = Set::<int>::empty();
                    crate::coupling::lemma_settle_step_down(&pre, self, voters@, granted@,
                        reply_terms@, k);
                }
            }
            return false;
        }

        // An accepted leader RPC can cancel this campaign while the broadcast
        // is yielding, and another campaign can begin before this result
        // arrives. Only the exact active term owns role changes and election
        // bookkeeping. A strictly higher response term was handled above,
        // because that evidence supersedes even a newer local campaign.
        if completion_action == ElectionCompletionAction::IGNORE_STALE as i32 {
            if election_debug {
                out.log(RAFT_LOG_INFO,
                    "[RAFT_ELECTION] server {} ignoring stale election result: result_term={} local_term={} election_term={} active={}",
                    &[(self.site_id_).arg(),
                     (term).arg(),
                     (self.current_term_).arg(),
                     (self.election_term_).arg(),
                     (self.election_in_progress_).arg()]);
            }
            proof {
                if on {
                    assert(pre.g_log_@.subrange(0, pre.g_log_@.len() as int) =~= pre.g_log_@);
                }
            }
            return false;
        }
        runtime_assert(completion_action
            == ElectionCompletionAction::APPLY_CURRENT as i32);  // [move, M10]
        if election_debug {
            out.log(RAFT_LOG_INFO,
                "[RAFT_ELECTION] server {} term {} vote outcome yes={} no={} highest_term_seen={} timeout={}",
                &[(self.site_id_).arg(),
                 (term).arg(),
                 (outcome.n_voted_yes_).arg(),
                 (outcome.n_voted_no_).arg(),
                 (outcome.term_).arg(),
                 (outcome.timeouted_).arg()]);
        }

        if outcome.yes_ {
            proof {
                assert forall|id:u16| #[trigger] yes_set.contains(id) implies
                    crate::election_refinement::yes_received(voters@,granted@,id) by {
                    let k=choose|k:int| 0<=k<voters@.len() && voters@[k]==id && granted@[k];
                }
                assert(exists|yes:Set<u16>| yes.len() >= n_total as int/2
                    && forall|id:u16| #[trigger] yes.contains(id) ==>
                        crate::election_refinement::yes_received(voters@,granted@,id));
            }

            runtime_assert(self.current_term_ >= term);  // [move, M10]
            self.election_in_progress_ = false;
            self.req_voting_ = false;

            if stopped
                || self.current_term_ != term
            {
                self.req_voting_ = false;
                return false;
            }

            self.set_is_leader(true, stopped, failover, out);  // [move, M3]
            out.log(RAFT_LOG_DEBUG,
                "site {} became leader for term {}",
                &[(self.site_id_).arg(),
                 (term).arg()]);
            if election_debug {
                out.log(RAFT_LOG_INFO,
                    "[RAFT_ELECTION] server {} won election term {} (votes yes={} no={})",
                    &[(self.site_id_).arg(),
                     (term).arg(),
                     (outcome.n_voted_yes_).arg(),
                     (outcome.n_voted_no_).arg()]);
            }

            if looping && self.is_leader_ {  // IsLeaderLocked
                out.log(RAFT_LOG_DEBUG,
                    "vote accepted {} curterm {}",
                    &[(loc_id).arg(),
                     (self.current_term_).arg()]);
                self.req_voting_ = false;
                proof {
                    if on {
                        // APPLY_CURRENT: the campaign of the current term runs
                        assert(pre.election_term_ as u64 == term && term == pre.current_term_);
                        assert(pre.election_term_ as int == pre.current_term_ as int);
                        self.g_log_@ = crate::coupling::settle_won_log(pre.g_log_@,
                            pre.config_members_@, voters@, granted@, reply_terms@, pre.g_votes_@, false);
                        self.g_votes_@ = pre.g_votes_@.union(crate::coupling::granted_ranks(
                            pre.config_members_@, voters@, granted@, voters@.len() as int));
                        self.g_match_@ = Map::<u64, u64>::empty();
                        self.g_next_@ = Map::<u64, u64>::empty();
                        crate::coupling::lemma_settle_won(&pre, self, voters@, granted@, reply_terms@,
                            term, n_total, yes_set, false);
                    }
                }
                true
            } else {
                out.log(RAFT_LOG_DEBUG,
                    "vote rejected {} curterm {}, do rollback",
                    &[(loc_id).arg(),
                     (self.current_term_).arg()]);
                    self.set_is_leader(false, stopped, failover, out);  // [move, M3]
                proof {
                    if on {
                        // APPLY_CURRENT: the campaign of the current term runs
                        assert(pre.election_term_ as u64 == term && term == pre.current_term_);
                        assert(pre.election_term_ as int == pre.current_term_ as int);
                        self.g_log_@ = crate::coupling::settle_won_log(pre.g_log_@,
                            pre.config_members_@, voters@, granted@, reply_terms@, pre.g_votes_@, true);
                        self.g_votes_@ = Set::<int>::empty();
                        self.g_match_@ = Map::<u64, u64>::empty();
                        self.g_next_@ = Map::<u64, u64>::empty();
                        crate::coupling::lemma_settle_won(&pre, self, voters@, granted@, reply_terms@,
                            term, n_total, yes_set, true);
                    }
                }
                false
            }
        } else if outcome.no_ {
            out.log(RAFT_LOG_DEBUG, "site {} requestvote rejected", &[(self.site_id_).arg()]);
            self.set_is_leader(false, stopped, failover, out);  // [move, M3]
            if election_debug {
                out.log(RAFT_LOG_INFO,
                    "[RAFT_ELECTION] server {} lost election term {} (yes={} no={}) highest_term={}",
                    &[(self.site_id_).arg(),
                     (term).arg(),
                     (outcome.n_voted_yes_).arg(),
                     (outcome.n_voted_no_).arg(),
                     (outcome.term_).arg()]);
            }
            if self.election_in_progress_
                && self.election_term_ == term as i64
            {
                self.election_in_progress_ = false;
            }
            self.req_voting_ = false;
            proof {
                if on {
                    self.g_log_@ = crate::coupling::step_aside_log(pre.g_log_@);
                    self.g_votes_@ = Set::<int>::empty();
                    crate::coupling::lemma_settle_aside(&pre, self, voters@, granted@, reply_terms@);
                }
            }
            false
        } else {
            out.log(RAFT_LOG_DEBUG, "vote timeout {}", &[(loc_id).arg()]);
            if election_debug {
                out.log(RAFT_LOG_INFO,
                    "[RAFT_ELECTION] server {} election timed out term {} (yes={} no={})",
                    &[(self.site_id_).arg(),
                     (term).arg(),
                     (outcome.n_voted_yes_).arg(),
                     (outcome.n_voted_no_).arg()]);
            }
            if self.election_in_progress_
                && self.election_term_ == term as i64
            {
                self.election_in_progress_ = false;
            }
            self.req_voting_ = false;
            proof {
                if on {
                    self.g_log_@ = crate::coupling::step_aside_log(pre.g_log_@);
                    self.g_votes_@ = Set::<int>::empty();
                    crate::coupling::lemma_settle_aside(&pre, self, voters@, granted@, reply_terms@);
                }
            }
            false
        }
    }

    // [move, M3] PublishAppliedIndexLocked's decision: the applied index
    // never moves backward; a caller that tries is a bug, so it is reported
    // rather than obeyed. `published` is the shell's mirror. Returns whether
    // the index was recorded. The caller holds mtx_.
    pub fn on_applied(&mut self, index: u64, published: u64,
                      out: &mut CoreOutput) -> bool  // [move, M7]
        requires old(self).inv(),
        ensures
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            old(self).ginv() ==> final(self).ginv(),  // [M12] unseen by the spec
            final(self).g_log_ == old(self).g_log_,  // [M12]
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        if raft_server_log_index_above(published, index) {
            out.log(RAFT_LOG_WARN,
                "[RAFT-APPLY] Site {} refusing to move applied index backward from {} to {}",
                &[(self.site_id_).arg(),
                 (published).arg(),
                 (index).arg()]);
            return false;
        }
        self.execute_index_ = index;
        true
    }

    // [move, M4] resetTimerLocked's state change. The clock read and the
    // timeout sample are parameters: the shell samples both where
    // resetTimerLocked did. Returns the previous heartbeat time, for the
    // shell's log line. Advances the generation, so a concurrent heartbeat
    // reset cannot leave a campaign running off an expired snapshot.
    pub fn reset_election_timer(&mut self, now: u64, timeout_us: u64) -> u64
        requires old(self).inv(),
        ensures
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(self).inv(),
            old(self).ginv() ==> final(self).ginv(),  // [M12] unseen by the spec
            final(self).g_log_ == old(self).g_log_,  // [M12]
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        let prev_time: u64 = self.last_heartbeat_time_;
        self.last_heartbeat_time_ = now;
        self.election_timeout_us_ = timeout_us;
        if self.election_timer_generation_ == u64::MAX {
            self.election_timer_generation_ = 1;
        } else {
            self.election_timer_generation_ += 1;
        }
        prev_time
    }

    // [move, M3] RaftServerBase::setIsLeader's decisions: the one place this
    // server's role changes. Its effects are actions, pushed where they used
    // to run: the new leader's no-op (APPEND_NOOP), the new follower's timer
    // reset (RESET_ELECTION), and the role's log entry and leader-change
    // callback (ROLE_SET, after mtx_ is released, [fix, F6]). `stopped` is
    // the shell's stop_ and `failover` its failover_; the caller holds mtx_.
    pub fn set_is_leader(&mut self, is_leader: bool, stopped: bool,
                         failover: bool, out: &mut CoreOutput)
        requires
            old(self).inv(),
            // becoming leader ends the campaign first, in a new epoch
            is_leader ==> !old(self).election_in_progress_,
            is_leader ==> old(self).pending_leader_term_ != Some(old(self).current_term_),
        ensures
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            final(self).raft_log_ == old(self).raft_log_,
            final(self).current_term_ == old(self).current_term_,
            final(self).commit_index_ == old(self).commit_index_,
            final(self).snapidx_ == old(self).snapidx_,
            final(self).election_in_progress_ == old(self).election_in_progress_,
            final(self).pending_leader_term_ == old(self).pending_leader_term_,
            final(self).config_members_ == old(self).config_members_,
            final(self).site_id_ == old(self).site_id_,
            final(self).round_ == old(self).round_,
            final(self).pending_rpcs_ == old(self).pending_rpcs_,
            final(self).decoded_terms_ == old(self).decoded_terms_,
            !is_leader ==> final(self).authority_rounds_ == old(self).authority_rounds_,
            !is_leader ==> final(self).heartbeat_round_ == old(self).heartbeat_round_,
            // [M12] the role it leaves, and what it does not touch
            final(self).vote_for_ == old(self).vote_for_,
            final(self).election_term_ == old(self).election_term_,
            !is_leader ==> !final(self).is_leader_,
            is_leader && !stopped ==> final(self).is_leader_,
            is_leader && stopped ==> final(self).is_leader_ == old(self).is_leader_,
            !is_leader ==> final(self).peers_ == old(self).peers_,
            !is_leader ==> final(self).peer_sites_ == old(self).peer_sites_,
            final(self).snapterm_ == old(self).snapterm_,
            final(self).snapidx_ == old(self).snapidx_,  // [Part B]
            final(self).gated_ == old(self).gated_,
            final(self).g_log_ == old(self).g_log_,  // [M12]
            final(self).g_votes_ == old(self).g_votes_,  // [M12]
            final(self).g_match_ == old(self).g_match_,  // [M12]
            final(self).g_next_ == old(self).g_next_,  // [M12]
            // [M12] a leader under failover starts its peer table at match 0
            is_leader && failover && !stopped ==> forall|o: int| 0 <= o < final(self).peers_.spec_len()
                ==> #[trigger] final(self).peers_.spec_match(o) == 0,
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        let prev_is_leader: bool = self.is_leader_;
        // raft_log_set_is_leader_entry's term, which it read first.
        let entry_term: u64 = self.current_term_;

        if is_leader && !prev_is_leader {
            // Leadership publication must not proceed once shutdown began.
            // [fix, F16] Its term half compared current_term_ with a copy
            // taken on the line before, so it never fired.
            // The one promotion, election_settle's, checks the campaign's
            // term against the current one before it calls here.
            if stopped {  // [fix, F16]
                out.log(RAFT_LOG_WARN,
                    "[RAFT_STATE] Site {} suppressing leadership publication for term {} (stopping)",
                    &[(self.site_id_).arg(),
                     (self.current_term_).arg()]);  // [fix, F16]
                out.push(CoreAction::role_set(entry_term, prev_is_leader,
                                              is_leader, false, false));
                return;
            }
        }

        if is_leader {
            // A heartbeat proof belongs to exactly one leadership term. Reset
            // the local generation BEFORE publishing this server as leader,
            // so delayed or historical acknowledgements cannot prove a quorum
            // in the new term.
            self.heartbeat_round_ = 0;
            self.read_quorum_confirmed_term_ = 0;
            self.read_quorum_confirmed_round_ = 0;
        }

        if is_leader && failover {
            let next_index: u64 = self.raft_log_.last_index() + 1;
            self.rebuild_peer_tables(next_index);
            let peers: usize = self.peers_.len();
            let mut ord: usize = 0;
            while ord < peers
                invariant
                    out.notes() == old(out).notes(),  // [M12] P2
                    self.inv(),
                    peers == self.peers_.spec_len(),
                    self.raft_log_ == old(self).raft_log_,
                    self.current_term_ == old(self).current_term_,
                    self.commit_index_ == old(self).commit_index_,
                    self.snapidx_ == old(self).snapidx_,
                    self.election_in_progress_ == old(self).election_in_progress_,
                    self.pending_leader_term_ == old(self).pending_leader_term_,
                    self.config_members_ == old(self).config_members_,
                    self.site_id_ == old(self).site_id_,
                    self.round_ == old(self).round_,
                    self.pending_rpcs_ == old(self).pending_rpcs_,
                    self.decoded_terms_ == old(self).decoded_terms_,
                    self.is_leader_ == old(self).is_leader_,
                    self.heartbeat_round_ == 0,
                    self.vote_for_ == old(self).vote_for_,
                    self.election_term_ == old(self).election_term_,
                    self.snapterm_ == old(self).snapterm_,
                    self.gated_ == old(self).gated_,
                    self.g_log_ == old(self).g_log_,  // [M12]
                    self.g_votes_ == old(self).g_votes_,  // [M12]
                    self.g_match_ == old(self).g_match_,  // [M12]
                    self.g_next_ == old(self).g_next_,  // [M12]
                    forall|o: int| 0 <= o < self.peers_.spec_len()
                        ==> #[trigger] self.peers_.spec_match(o) == 0,  // [M12]
                decreases peers - ord,
            {
                let site: u16 = self.peer_site_at(ord);
                out.log(RAFT_LOG_DEBUG,
                    "loc_id_={} match_index_[{}]={}, next_index_[{}]={}",
                    &[(self.loc_id_).arg(),
                     (site).arg(),
                     (self.peers_.match_index(ord)).arg(),
                     (site).arg(),
                     (self.peers_.next_index(ord)).arg()]);
                ord += 1;
            }
        }

        // These two MUST be computed before is_leader_ is assigned, or they
        // both become false.
        let become_new_leader: bool = is_leader && !self.is_leader_;
        let become_new_follower: bool = !is_leader && self.is_leader_;

        self.is_leader_ = is_leader;

        // Becoming leader establishes self as the known leader. Becoming a
        // follower deliberately PRESERVES a hint learned from AppendEntries
        // or InstallSnapshot; transitions with no known leader clear it at
        // their own call sites.
        self.current_leader_id_ = raft_server_leader_hint_after_transition(
            is_leader,
            !is_leader && self.current_leader_id_ != RAFT_SERVER_INVALID_SITE_ID,
            self.site_id_,
            self.current_leader_id_);

        // Only on an actual transition, not on a no-op call.
        if become_new_leader || become_new_follower {
            out.log(RAFT_LOG_INFO,
                "RaftServer::setIsLeader site_id_ {} become_new_leader {} become_new_follower {} isLeader {}",
                &[(self.site_id_).arg(),
                 (become_new_leader).arg(),
                 (become_new_follower).arg(),
                 (is_leader).arg()]);
        }

        if become_new_leader {
            out.log(RAFT_LOG_INFO,
                "[RAFT_STATE] setIsLeader transition LEADER: site {} term {} prev_is_leader={} become_new_leader={}",
                &[(self.site_id_).arg(),
                 (self.current_term_).arg(),
                 (prev_is_leader).arg(),
                 (become_new_leader).arg()]);
            out.push(CoreAction::append_noop());
        } else if become_new_follower {
            out.log(RAFT_LOG_INFO,
                "[RAFT_STATE] setIsLeader transition FOLLOWER: site {} term {} prev_is_leader={} become_new_follower={}",
                &[(self.site_id_).arg(),
                 (self.current_term_).arg(),
                 (prev_is_leader).arg(),
                 (become_new_follower).arg()]);

            // Resetting the timer here is what prevents an instant election
            // after a resume: last_heartbeat_time_ is stale from before the
            // pause, so counting from NOW gives the current leader time to
            // send a heartbeat first. Standard Raft: a server stepping down
            // resets its timer.
            out.push(CoreAction::reset_election(TimerResetReason::BECAME_FOLLOWER));
            out.log(RAFT_LOG_INFO,
                "[RAFT_VIEW] Server {} stepping down as leader for partition {}",
                &[(self.site_id_).arg(),
                 (self.partition_id_).arg()]);
        }

        // The leader-change callback, so RaftWorker can retarget clients to
        // the new leader after an election.
        out.push(CoreAction::role_set(entry_term, prev_is_leader, is_leader,
                                      become_new_leader, become_new_follower));
    }

    // [move, M3] RaftServerBase::stepDown. CALLER MUST HOLD mtx_. Demotion
    // is terminal for the election in progress as well as for the leadership
    // epoch that is ending.
    pub fn step_down(&mut self, stopped: bool, failover: bool,
                     out: &mut CoreOutput)
        requires old(self).inv(),
        ensures
            crate::coupling::log_kept(old(self), final(self)),  // [M12] P2
            crate::coupling::log_fold(old(self), final(self), 0, None),  // [M12] P2
            final(out).notes() == old(out).notes(),  // [M12] P2
            final(self).inv(),
            final(self).raft_log_ == old(self).raft_log_,
            final(self).current_term_ == old(self).current_term_,
            final(self).commit_index_ == old(self).commit_index_,
            final(self).snapidx_ == old(self).snapidx_,
            final(self).pending_leader_term_ == old(self).pending_leader_term_,
            final(self).config_members_ == old(self).config_members_,
            final(self).site_id_ == old(self).site_id_,
            final(self).round_ == old(self).round_,
            final(self).pending_rpcs_ == old(self).pending_rpcs_,
            final(self).decoded_terms_ == old(self).decoded_terms_,
            !final(self).election_in_progress_,
            // [M12] the role it leaves, and what it does not touch
            !final(self).is_leader_,
            final(self).vote_for_ == old(self).vote_for_,
            final(self).election_term_ == old(self).election_term_,
            final(self).peers_ == old(self).peers_,
            final(self).peer_sites_ == old(self).peer_sites_,
            final(self).snapterm_ == old(self).snapterm_,
            final(self).snapidx_ == old(self).snapidx_,  // [Part B]
            final(self).gated_ == old(self).gated_,
            final(self).g_log_ == old(self).g_log_,  // [M12]
            final(self).g_votes_ == old(self).g_votes_,  // [M12]
            final(self).g_match_ == old(self).g_match_,  // [M12]
            final(self).g_next_ == old(self).g_next_,  // [M12]
    {
        proof {  // [M12] P2: the log and boundary, kept
            crate::coupling::lemma_fold_same(self.raft_log_, self.raft_log_, (self.snapidx_, self.snapterm_));
        }
        out.log(RAFT_LOG_INFO,
            "[SPEC-RAFT] Site {}: Stepping down as leader (term={})",
            &[(self.site_id_).arg(),
             (self.current_term_).arg()]);

        // Handles the leadership-change callback, the timer reset, and the
        // rest of the follower transition.
        self.set_is_leader(false, stopped, failover, out);

        // A late higher-term response can arrive after this server has
        // already entered a new candidacy.
        self.req_voting_ = false;
        self.election_in_progress_ = false;

        out.push(CoreAction::reset_election(TimerResetReason::STEP_DOWN));

        out.log(RAFT_LOG_INFO,
            "[SPEC-RAFT] Site {}: Step-down complete, now follower",
            &[(self.site_id_).arg()]);
    }
}

// [move, M5] The election timer's gather as a core call: the timer state read
// in one scope at `now` (the shell's clock read), and whether the timeout
// fired. The caller holds mtx_. A free function after ElectionTick rather
// than a RaftCore method, so the transpiled C++ declares the type first.
pub fn raft_election_tick<C>(core: &RaftCore<C>, now: u64) -> ElectionTick {
    let heartbeat_time: u64 = core.last_heartbeat_time_;
    // [move, M10] The same wrap start_election's elapsed time has: `now` is
    // read before mtx_, and release builds always wrapped it.
    let time_elapsed: u64 = now.wrapping_sub(heartbeat_time);
    let election_timeout: u64 = core.election_timeout_us_;
    ElectionTick::new(
        time_elapsed,
        election_timeout,
        heartbeat_time,
        core.election_timer_generation_,
        core.current_term_,
        core.vote_for_,
        raft_server_election_timeout_has_fired(
            core.is_leader_, time_elapsed, election_timeout),
    )
}

// The inbound RPC bodies live here rather than in server_cc.rs, next to the
// OnRequestVote / OnAppendEntries methods that call them: server_cc imports
// this module, and a C++20 module graph may not be cyclic, so the transpiled
// C++ lane needed the callee on this side of the edge.
// ==========================================================================
// INBOUND RequestVote
// ==========================================================================

// OnRequestVote's whole body, as Rust. The caller holds mtx_ for the
// duration, exactly as the C++ did -- the lock stays in C++ because
// RaftCheckedMutex is a C++ type and because moving lock/unlock into a Rust
// body would lose RAII across this function's many early returns.
//
// [move, M5] A core call: it takes the core, and what it needs from the
// shell (stop_, failover_, raft_election_debug_enabled()) as parameters.
//
// The caller also passes `candidate_is_current_voter` rather than this
// reading current_config_: that member is a std::set that has not moved into
// the state struct, and computing the predicate on the C++ side keeps the
// rejection log line's level short-circuit where it belongs.
#[allow(clippy::too_many_arguments)]
pub fn raft_on_request_vote<C: Clone>(
    core: &mut RaftCore<C>,
    stopped: bool,
    candidate_is_current_voter: bool,
    lst_log_idx: u64,
    lst_log_term: i64,
    can_id: u16,
    can_term: i64,
    reply_term: &mut i64,
    vote_granted: &mut i8,
    failover: bool,  // [move, M5]
    election_debug: bool,  // [move, M5]
    out: &mut CoreOutput,  // [move, M3]
)
    requires
        old(core).inv(),
        // the host contract: a term off the wire is below the ceiling
        (can_term as int) < raft_index_limit(),
    ensures
        crate::membership_coupling::vote_effect(old(core),final(core),stopped,
            candidate_is_current_voter,can_id,can_term,lst_log_idx,lst_log_term,
            *final(vote_granted) != 0,*final(reply_term)),
        crate::coupling::log_kept(old(core), final(core)),  // [M12] P2
        crate::coupling::log_fold(old(core), final(core), 0, None),  // [M12] P2
        final(out).notes() == old(out).notes(),  // [M12] P2
        final(core).inv(),
        // [M12] the request's group (coupling::vote_group), for a request
        // from another member: a higher term taken up steps down first; the
        // answer is the group's one send, back to the candidate
        old(core).ginv() && old(core).gated_ && old(core).config_members_@.contains(can_id)
            && can_id != old(core).site_id_ ==> {
            &&& final(core).ginv()
            &&& final(core).g_log_@ == crate::coupling::vote_group(old(core).g_log_@,
                    crate::coupling::rank(old(core).config_members_@, can_id),
                    crate::coupling::request_vote_msg(old(core).config_members_@, can_id,
                        can_term, lst_log_idx, lst_log_term),
                    crate::coupling::vote_steps(stopped, candidate_is_current_voter, can_term,
                        lst_log_term, old(core).current_term_),
                    *final(vote_granted) != 0, *final(reply_term) as int, old(core).my_rank())
        },
{
    let ghost pre = *core;
    request_vote_effect(core,stopped,candidate_is_current_voter,lst_log_idx,lst_log_term,
        can_id,can_term,reply_term,vote_granted,failover,election_debug,out);
    proof {
        crate::coupling::lemma_fold_same(pre.raft_log_,core.raft_log_,(pre.snapidx_,pre.snapterm_));
        if pre.ginv() && pre.gated_ && pre.config_members_@.contains(can_id) && can_id != pre.site_id_ {
            let stepped = crate::coupling::vote_steps(stopped,candidate_is_current_voter,
                can_term,lst_log_term,pre.current_term_);
            let src = crate::coupling::rank(pre.config_members_@,can_id);
            let msg = crate::coupling::request_vote_msg(pre.config_members_@,can_id,
                can_term,lst_log_idx,lst_log_term);
            core.g_log_@ = crate::coupling::vote_group(pre.g_log_@,src,msg,stepped,
                *vote_granted != 0,*reply_term as int,pre.my_rank());
            if stepped { core.g_votes_@ = Set::<int>::empty(); }
            crate::coupling::lemma_view_len(&pre);
            if pre.raft_log_.view().len() > 0 {
                assert(pre.log_view().last().term == pre.raft_log_.view().last().spec_term() as int);
            }
            assert(crate::membership_coupling::native_last_term(&pre) == crate::coupling::last_term_of(&pre));
            crate::coupling::lemma_vote_group(&pre,core,can_id,can_term,lst_log_idx,lst_log_term,
                stepped,*vote_granted != 0,*reply_term);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn request_vote_effect<C: Clone>(
    core: &mut RaftCore<C>,
    stopped: bool,
    candidate_is_current_voter: bool,
    lst_log_idx: u64,
    lst_log_term: i64,
    can_id: u16,
    can_term: i64,
    reply_term: &mut i64,
    vote_granted: &mut i8,
    failover: bool,  // [move, M5]
    election_debug: bool,  // [move, M5]
    out: &mut CoreOutput,  // [move, M3]
)
    requires
        old(core).inv(),
        // the host contract: a term off the wire is below the ceiling
        (can_term as int) < raft_index_limit(),
    ensures
        final(core).inv(), final(out).notes() == old(out).notes(),
        crate::membership_coupling::vote_effect(old(core),final(core),stopped,
            candidate_is_current_voter,can_id,can_term,lst_log_idx,lst_log_term,
            *final(vote_granted) != 0,*final(reply_term)),
        final(core).g_log_ == old(core).g_log_,
        final(core).g_votes_ == old(core).g_votes_,
        final(core).g_match_ == old(core).g_match_,
        final(core).g_next_ == old(core).g_next_,

{
    if stopped {
        *reply_term = core.current_term_ as i64;
        *vote_granted = 0;

        return;
    }

    if can_term < 0 || lst_log_term < 0 || !candidate_is_current_voter {
        *reply_term = core.current_term_ as i64;
        *vote_granted = 0;

        return;
    }

    let cur_term = core.current_term_;
    // UNSIGNED, deliberately. The C++ this replaces was
    // `if (can_term < cur_term)` with can_term an int64_t and cur_term a
    // uint64_t, and C++'s usual arithmetic conversions make that an UNSIGNED
    // comparison. Writing it as `can_term < cur_term as i64` instead -- the
    // obvious-looking translation -- is a different function: once
    // current_term_ passes INT64_MAX the cast goes negative, a non-negative
    // can_term is never below it, this rejection is skipped, and the
    // fall-through can GRANT a vote to a candidate whose term is far below
    // ours. current_term_ is a u64 taken straight off the wire with no
    // clamp, so that state is reachable from a peer.
    //
    // can_term >= 0 is already guaranteed above, so the cast to u64 is the
    // faithful spelling.
    if (can_term as u64) < cur_term {
        core.do_vote(lst_log_idx, lst_log_term, can_id, can_term,
                     reply_term, vote_granted, false, stopped, failover,
                     election_debug, out);

        return;
    }

    // Already voted for someone ELSE this term. Raft allows re-granting to
    // the same candidate, which is why the identity is compared and not just
    // the presence of a vote.
    // u64 here too, for the same reason and so the two comparisons cannot
    // drift apart. Equality happens to be unaffected by the signedness, but
    // relying on that is how the bug above got written.
    if (can_term as u64) == cur_term
        && core.vote_for_ != RAFT_SERVER_INVALID_SITE_ID
        && core.vote_for_ != can_id
    {
        core.do_vote(lst_log_idx, lst_log_term, can_id, can_term,
                     reply_term, vote_granted, false, stopped, failover,
                     election_debug, out);

        return;
    }

    // Every grant, including an idempotent retry, must still carry an
    // up-to-date candidate log. Defensive against damaged or legacy
    // persistent state, and the RequestVote rule in its direct form.
    // The last log index is not below the snapshot boundary.
    runtime_assert(core.raft_log_.last_index() >= core.snapidx_);  // [move, M10]
    let lstoff = core.raft_log_.last_index() - core.snapidx_;
    let curlstterm = core.election_last_log_term();
    let curlstidx = core.raft_log_.last_index();
    let candidate_log_is_current = raft_server_candidate_log_is_at_least(
        lst_log_term, curlstterm, lst_log_idx, curlstidx);

    if raft_server_vote_is_idempotent(can_term as u64, cur_term,
                                      core.vote_for_, can_id)
        && candidate_log_is_current
    {
        core.do_vote(lst_log_idx, lst_log_term, can_id, can_term,
                     reply_term, vote_granted, true, stopped, failover,
                     election_debug, out);

        return;
    }

    // Snapshot-aware offset invariant.
    runtime_assert(lstoff + core.snapidx_ == core.raft_log_.last_index());  // [move, M10]

    let grant = candidate_log_is_current;
    core.do_vote(lst_log_idx, lst_log_term, can_id, can_term,
                 reply_term, vote_granted, grant, stopped, failover,
                 election_debug, out);

}

// ==========================================================================
// INBOUND AppendEntries
// ==========================================================================

// PHASE 0 of the heartbeat round, which is the whole locked section of
// RaftServer::HeartbeatPhase0.
//
// Everything it decides is now Rust: whether the round runs at all, whether
// the leader epoch changed under the fiber, whether the read-index round may
// advance, which members the round admits, and whether the majority-matched
// index may be committed. Every piece of state it touches was already a DSL
// type -- RaftCore, PeerTable, RaftLog, HeartbeatRoundScope,
// PendingTable, AuthorityLedger -- which is what made the phase convertible
// at all; this is the first body to be assembled out of them rather than
// alongside them.
//
// Three things stay in C++ on purpose, and they are the only three:
//   - taking mtx_, because a std::mutex has no Rust spelling here;
//   - EnqueueCommittedEntries, which is the apply queue, i.e. I/O. It is
//     driven by the range this returns, so the DECISION to commit is Rust
//     and only the hand-off is not;
//   - the Log_debug calls, which must keep their level short-circuit. A DSL
//     body logs through log_line, which evaluates unconditionally, and this
//     runs once per follower per round.
//
// Cross-carrier note: RaftCore, PeerTable and RaftLog live in
// server.h. Referencing a TYPE across carriers works exactly as referencing
// a free function does -- `use crate::server_h::X` on the Rust side, and the
// emitter writes the name unqualified, which resolves because both blocks
// sit in namespace janus. No shim namespace is needed for types.
// OnAppendEntries' body, as Rust. The caller holds mtx_ throughout.
//
// The wire payload never crosses. C++ decodes it once -- it is the only side
// that can, since janus::Command is opaque here -- and hands over three
// scalars plus the incoming entries' TERMS. Rust makes every protocol
// decision from those, and when it decides to append it calls back through
// raft_ae_apply_incoming, which builds the entries C++-side. That ordering
// keeps the original's laziness: entries are constructed only for a payload
// that is actually being written, not for one about to be rejected, which
// matters because backtracking rejects are common during log repair.
//
// AppendReport is diagnostics only. The caller acts on nothing in it; it
// exists so the two rejection log lines can keep their level short-circuit
// and still name which check failed.
#[repr(C)]
pub struct AppendReport {
    accepted_: bool,
    term_ok_: bool,
    index_ok_: bool,
    prev_term_ok_: bool,
    refused_committed_conflict_: bool,
    unauthoritative_: bool,
    conflict_index_: u64,
    local_prev_term_: u64,
}

impl AppendReport {
    pub fn accepted(&self) -> bool {
        self.accepted_
    }

    pub fn term_ok(&self) -> bool {
        self.term_ok_
    }

    pub fn index_ok(&self) -> bool {
        self.index_ok_
    }

    pub fn prev_term_ok(&self) -> bool {
        self.prev_term_ok_
    }

    // The append was refused because it would rewrite an entry at or below
    // commit_index_/execute_index_. A legitimate leader never does this.
    pub fn refused_committed_conflict(&self) -> bool {
        self.refused_committed_conflict_
    }

    // Rejected at the authoritative-sender gate, before term_ok, index_ok or
    // prev_term_ok were ever evaluated. The caller needs this to pick the
    // right log line: reporting those three as "failed" when they were never
    // computed is a lie, and it hides a distinct failure mode behind the
    // generic one.
    pub fn unauthoritative(&self) -> bool {
        self.unauthoritative_
    }

    pub fn conflict_index(&self) -> u64 {
        self.conflict_index_
    }

    pub fn local_prev_term(&self) -> u64 {
        self.local_prev_term_
    }
}

// [move, M11] The inbound AppendEntries payload, as the core sees it: a
// trusted, opaque view of the wire command (the shell's WireBatch). The core
// asks for it only after its gates pass, in the order the C++ did: the terms
// first (decode_terms, which also validates the count), then each appended
// entry (entry_at, one handle clone and the entry's cached facts, M6).
pub trait InboundBatch<C> {
    // Whether the RPC carries a payload at all (ghost). The shell builds the
    // batch from the flag it also passes the core as `has_cmd`.
    spec fn spec_has_payload(&self) -> bool;

    // [M12] The payload's entries as the leader encoded them (ghost): what
    // the follower's ghost log receives (coupling::comp_msg). The host
    // contract: the codec hands the core the leader's entries.
    spec fn spec_entries(&self) -> Seq<RaftEntry<C>>;

    // Fills `terms` with one term per encoded entry -- its length IS the
    // decoded count -- and reports whether that count fits after
    // leader_prev_log_index and every term is a Raft term ([fix, F4]).
    //
    // The host contract (unverified: the shell implements this): no payload
    // decodes to no terms, and a batch the decoder accepts ends below the
    // index ceiling, which no leader's log reaches.
    fn decode_terms(&self, leader_prev_log_index: u64, terms: &mut Vec<i64>) -> (r: bool)
        ensures
            !self.spec_has_payload() ==> final(terms)@.len() == 0,
            r ==> leader_prev_log_index as int + final(terms)@.len() < raft_index_limit(),
            // [M12] no payload is no entries; an accepted decode reads the
            // entries' terms, each a Raft term (F4), and every entry has a
            // value
            !self.spec_has_payload() ==> self.spec_entries().len() == 0,
            r ==> final(terms)@.len() == self.spec_entries().len(),
            r ==> forall|k: int| 0 <= k < final(terms)@.len()
                ==> #[trigger] final(terms)@[k] == self.spec_entries()[k].spec_term()
                    && final(terms)@[k] >= 1,
            forall|k: int| 0 <= k < self.spec_entries().len()
                ==> (#[trigger] self.spec_entries()[k]).spec_has_value();
    // The entry at position k (0-based) of the payload decode_terms read.
    fn entry_at(&self, k: u64) -> (r: RaftEntry<C>)  // [move, M11]
        requires (k as int) < self.spec_entries().len(),  // [M12]
        ensures r == self.spec_entries()[k as int];  // [M12]
}

// [move, M5] A core call: the caller holds mtx_, and passes the payload as
// a WireBatch, the decode scratch, and the shell's failover_.
// unnecessary_unwrap: the per-slot lookup below uses is_some()/unwrap() with
// an explicit `&RaftEntry` binding rather than `if let`. `if let` is the
// better Rust and it transpiles, but the emitter renders the binding with a
// dot where the C++ needs an arrow, and an inferred binding COPIES the entry.
#[allow(clippy::too_many_arguments, clippy::unnecessary_unwrap)]
#[verifier::rlimit(120)]  // [M12] the handler and its proof, one query
#[verifier::spinoff_prover]  // [M12] P2: its own solver, so the module's earlier queries do not tip it
pub fn raft_on_append_entries<C: Clone, W: InboundBatch<C>>(
    core: &mut RaftCore<C>,
    wire: &W,  // [move, M5] [move, M11]
    stopped: bool,
    sender_is_current_voter: bool,
    has_cmd: bool,
    leader_current_term: u64,
    leader_site_id: u16,
    leader_prev_log_index: u64,
    leader_prev_log_term: u64,
    leader_commit_index: u64,
    follower_append_ok: &mut u64,
    follower_current_term: &mut u64,
    follower_last_log_index: &mut u64,
    failover: bool,  // [move, M5]
    out: &mut CoreOutput,  // [move, M3]
) -> AppendReport
    requires
        old(core).inv(),
        // the host contract: a term off the wire is below the ceiling, and
        // has_cmd is the flag the batch was built from
        (leader_current_term as int) < raft_index_limit(),
        has_cmd == wire.spec_has_payload(),
    ensures
        crate::append_refinement::native_wf(old(core)) && leader_site_id != old(core).site_id_ ==>
            crate::append_refinement::effect(old(core),final(core),wire.spec_entries(),
                leader_current_term,leader_prev_log_index,leader_prev_log_term,leader_commit_index,
                *final(follower_append_ok) != 0,*final(follower_current_term),*final(follower_last_log_index)),
        // [M12] P2: the log from the first write on is the batch's, the rest kept
        old(out).unmarked() ==> crate::coupling::log_fold(old(core), final(core), final(out).spec_log_from(), final(out).spec_snap()),
        final(out).spec_snap() == old(out).spec_snap(),
        final(out).spec_persist() == old(out).spec_persist(),
        final(core).inv(),
        // [M12] the RPC's group (coupling::ae_log), for a message from
        // another server (F9 drops this server's own): StepDown when its
        // higher term is taken up, then the refusal (at the term the handler
        // ends at), or the accepted message or components, whose last answer
        // is the reply
        old(core).ginv() && old(core).gated_ && leader_site_id != old(core).site_id_ ==> {
            &&& final(core).ginv()
            &&& crate::coupling::ae_log_ok(final(core).g_log_@, old(core).g_log_@,
                    crate::coupling::ae_view(old(core), wire, leader_site_id, leader_current_term,
                        leader_prev_log_index, leader_prev_log_term, leader_commit_index),
                    *final(follower_append_ok) != 0, old(core).log_view(),
                    old(core).commit_index_ as int, *final(follower_current_term) as int)
        },
{
    let ghost pre = *core;
    let report = append_entries_effect(core,wire,stopped,sender_is_current_voter,has_cmd,
        leader_current_term,leader_site_id,leader_prev_log_index,leader_prev_log_term,leader_commit_index,
        follower_append_ok,follower_current_term,follower_last_log_index,failover,out);
    proof {
        let physical = *core;
        let es = wire.spec_entries();
        let f0 = choose|f:int| crate::append_refinement::accepted_entries(pre.raft_log_.view(),physical.raft_log_.view(),pre.snapidx_,pre.raft_log_.spec_last_index(),pre.commit_index_,es,leader_prev_log_index as int,f);
        if pre.ginv() && pre.gated_ && leader_site_id != pre.site_id_ {
            let x = crate::coupling::ae_view(&pre,wire,leader_site_id,leader_current_term,
                leader_prev_log_index,leader_prev_log_term,leader_commit_index);
            let accepted = *follower_append_ok != 0;
            let stepped = core.current_term_ > pre.current_term_;
            let aside = !stepped && !accepted && pre.role_view() is Candidate
                && core.role_view() is Follower;
            core.g_log_@ = crate::coupling::ae_log(pre.g_log_@,x,stepped,aside,accepted,
                pre.log_view(),pre.commit_index_ as int,core.current_term_ as int);
            if stepped || aside {core.g_votes_@ = Set::<int>::empty();}
            if accepted { assert(crate::append_refinement::accepted_log(&pre,core,es,leader_prev_log_index as int,f0)); }
            crate::append_refinement::fixed_bridge(&pre,core,x,accepted,*follower_current_term,*follower_last_log_index);
        }
        if crate::append_refinement::native_wf(&pre) && leader_site_id != pre.site_id_ && *follower_append_ok != 0 {
            assert(crate::append_refinement::accepted_log(&pre,core,es,leader_prev_log_index as int,f0));
        }
    }
    report
}

#[allow(clippy::too_many_arguments, clippy::unnecessary_unwrap)]
#[verifier::rlimit(120)]
#[verifier::spinoff_prover]
fn append_entries_effect<C: Clone, W: InboundBatch<C>>(
    core: &mut RaftCore<C>,
    wire: &W,  // [move, M5] [move, M11]
    stopped: bool,
    sender_is_current_voter: bool,
    has_cmd: bool,
    leader_current_term: u64,
    leader_site_id: u16,
    leader_prev_log_index: u64,
    leader_prev_log_term: u64,
    leader_commit_index: u64,
    follower_append_ok: &mut u64,
    follower_current_term: &mut u64,
    follower_last_log_index: &mut u64,
    failover: bool,  // [move, M5]
    out: &mut CoreOutput,  // [move, M3]
) -> AppendReport
    requires
        old(core).inv(),
        // the host contract: a term off the wire is below the ceiling, and
        // has_cmd is the flag the batch was built from
        (leader_current_term as int) < raft_index_limit(),
        has_cmd == wire.spec_has_payload(),
    ensures
        crate::append_refinement::native_wf(old(core)) && leader_site_id != old(core).site_id_ ==>
            crate::append_refinement::effect(old(core),final(core),wire.spec_entries(),
                leader_current_term,leader_prev_log_index,leader_prev_log_term,leader_commit_index,
                *final(follower_append_ok) != 0,*final(follower_current_term),*final(follower_last_log_index)),
        // [M12] P2: the log from the first write on is the batch's, the rest kept
        old(out).unmarked() ==> crate::coupling::log_fold(old(core), final(core), final(out).spec_log_from(), final(out).spec_snap()),
        final(out).spec_snap() == old(out).spec_snap(),
        final(out).spec_persist() == old(out).spec_persist(),
        final(core).inv(),
        final(core).g_log_ == old(core).g_log_,
        final(core).g_votes_ == old(core).g_votes_,
        final(core).g_match_ == old(core).g_match_,
        final(core).g_next_ == old(core).g_next_,

{
    let ghost pre = *core;
    proof {  // [M12] P2: a path that writes nothing keeps all
        crate::coupling::lemma_fold_same(pre.raft_log_, pre.raft_log_, (pre.snapidx_, pre.snapterm_));
    }
    let mut report = AppendReport {
        accepted_: false,
        term_ok_: false,
        index_ok_: false,
        prev_term_ok_: false,
        refused_committed_conflict_: false,
        unauthoritative_: false,
        conflict_index_: 0,
        local_prev_term_: 0,
    };

    if stopped {
        *follower_append_ok = 0;
        *follower_current_term = core.current_term_;
        *follower_last_log_index = core.raft_log_.last_index();
        proof {

        }
        return report;
    }

    let leader_has_higher_term =
        raft_server_observed_higher_term(leader_current_term, core.current_term_);
    let leader_term_is_stale =
        raft_server_vote_term_is_stale(leader_current_term, core.current_term_);
    let sender_is_self = leader_site_id == core.site_id_;
    let has_known_leader = core.current_leader_id_ != RAFT_SERVER_INVALID_SITE_ID;
    let known_leader_matches_sender = core.current_leader_id_ == leader_site_id;
    if !sender_is_current_voter
        || leader_term_is_stale
        || !raft_server_leader_rpc_sender_is_authoritative(
            leader_has_higher_term,
            core.is_leader_,
            sender_is_self,
            has_known_leader,
            known_leader_matches_sender,
        )
    {
        report.unauthoritative_ = true;
        *follower_append_ok = 0;
        *follower_current_term = core.current_term_;
        *follower_last_log_index = core.raft_log_.last_index();
        proof {

        }
        return report;
    }

    // Decode the wire payload HERE, not before the gates. The original did
    // the marshallable_cast and the count validation at exactly this point,
    // after a stopped server and an unauthoritative sender had already
    // returned. Hoisting it above them would make every rejected
    // AppendEntries pay a dynamic cast and N refcount bumps, on a path a
    // remote peer drives -- and backtracking rejects are common during log
    // repair.
    // decode_terms fills decoded_terms, one term per encoded entry, so its
    // length IS the decoded count.
    let append_payload_valid = wire.decode_terms(leader_prev_log_index,
                                                 &mut core.decoded_terms_);  // [move, M1]
    let decoded_count: u64 = core.decoded_terms_.len() as u64;  // [move, M1]

    let term_ok =
        raft_server_append_term_is_acceptable(leader_current_term, core.current_term_);
    let compacted_prefix_miss = leader_prev_log_index != 0
        && leader_prev_log_index < core.raft_log_.base()
        && leader_prev_log_index != core.snapidx_;
    let index_ok =
        leader_prev_log_index <= core.raft_log_.last_index() && !compacted_prefix_miss;

    // THE LOG-MATCHING CHECK. A follower legitimately may not hold
    // leaderPrevLogIndex -- discovering that is the point, and what drives
    // the leader's backtracking. An absent entry falls through to term 0 and
    // the mismatch is reported rather than manufactured.
    let mut local_prev_term: u64 = 0;
    if leader_prev_log_index == 0 {
        local_prev_term = 0;
    } else if leader_prev_log_index == core.snapidx_ {
        // The snapshot boundary is still valid when entries are compacted.
        local_prev_term = core.snapterm_ as u64;
    } else if leader_prev_log_index <= core.raft_log_.last_index()
        && !compacted_prefix_miss
        && core.raft_log_.holds(leader_prev_log_index)
    {
        local_prev_term =
            core.raft_log_.get(leader_prev_log_index).unwrap().term() as u64;
    }
    let prev_term_ok = leader_prev_log_index == 0 || local_prev_term == leader_prev_log_term;

    report.term_ok_ = term_ok;
    report.index_ok_ = index_ok;
    report.prev_term_ok_ = prev_term_ok;
    report.local_prev_term_ = local_prev_term;

    // [M12] whether the RPC's higher term is taken up (its StepDown)
    let ghost stepped = term_ok && leader_current_term > core.current_term_;
    // Reset the timer for any current-term leader, even when the log
    // conflicts, so a follower being repaired by backtracking does not keep
    // starting elections.
    if term_ok {
        if raft_server_observed_higher_term(leader_current_term, core.current_term_) {
            let prev_term = core.current_term_;
            core.current_term_ = leader_current_term;
            core.vote_for_ = RAFT_SERVER_INVALID_SITE_ID;
            // Publish the accepted leader before any leader-change callback
            // can observe the follower transition.
            core.current_leader_id_ = raft_server_leader_hint_after_transition(
                false, true, core.site_id_, leader_site_id);
            let now_term: u64 = core.current_term_;
            core.log_term_change("AppendEntries leader term is newer",
                                 prev_term, now_term, leader_site_id, out);  // [move, M7]
            // `stopped` is the caller's read of stop_, under this same lock.
            if core.is_leader_ {
                // The central transition, so no leadership state survives an
                // accepted competing leader epoch.
                core.step_down(stopped, failover, out);  // [move, M3]
            } else {
                core.set_is_leader(false, stopped, failover, out);  // [move, M3]
            }
            core.req_voting_ = false;
            core.election_in_progress_ = false;
        }
        // Refresh the hint for current-term contact too; a higher-term sender
        // was already published above, before its role transition.
        core.current_leader_id_ = raft_server_leader_hint_after_transition(
            false, true, core.site_id_, leader_site_id);
        out.push(CoreAction::reset_election(TimerResetReason::APPEND_ENTRIES));  // [move, M3]
    }

    if !(raft_server_append_is_acceptable(term_ok, index_ok, prev_term_ok)
         && append_payload_valid)
    {
        *follower_append_ok = 0;
        *follower_current_term = core.current_term_;
        *follower_last_log_index = core.raft_log_.last_index();
        proof {

        }
        return report;
    }

    // Any accepted leader RPC establishes follower state even in our current
    // term. Cancel an outstanding election before its delayed result can
    // promote this server after the accepted AppendEntries.
    if core.is_leader_ {
        core.step_down(stopped, failover, out);  // [move, M3]
    } else {
        core.set_is_leader(false, stopped, failover, out);  // [move, M3]
    }
    core.req_voting_ = false;
    core.election_in_progress_ = false;

    let old_last_log_index = core.raft_log_.last_index();
    let count = if has_cmd { decoded_count } else { 0 };
    let accepted_through = raft_server_append_sent_end(leader_prev_log_index, count);

    // Raft's conflict rule is deliberately narrower than "replace through the
    // RPC end". Concurrent RPCs can complete out of order: if an older
    // payload is already identical through its end, the follower must keep
    // any newer suffix it has since accepted. Only the first missing or
    // term-conflicting slot starts an overwrite.
    let (have_first_write,truncate_suffix,first_write_index,_matched) =
        crate::append_scan::first_conflict(core,leader_prev_log_index);

    if truncate_suffix
        && first_write_index <= (if core.commit_index_ > core.execute_index_ {
               core.commit_index_
           } else {
               core.execute_index_
           })
    {
        // A legitimate leader never conflicts with a committed entry. Do not
        // let malformed or internally inconsistent input rewrite applied
        // state; reject before memory changes.
        report.refused_committed_conflict_ = true;
        report.conflict_index_ = first_write_index;
        *follower_append_ok = 0;
        *follower_current_term = core.current_term_;
        *follower_last_log_index = core.raft_log_.last_index();
        proof {

        }
        return report;
    }

    // a write starts at or above the log's base: below it, the slot would be
    // at or below the commit index, which the check above refused
    assert(have_first_write ==> core.raft_log_.spec_base() <= first_write_index);
    let ghost mut trunc: Seq<RaftEntry<C>> = Seq::<RaftEntry<C>>::empty();  // [M12] the log, cut
    let ghost log0 = core.raft_log_;  // [M12] P2: the log before the write
    if have_first_write {
        // Two operations that cannot leave a hole: drop the divergent suffix,
        // then re-append in index order. truncate_from is a no-op when
        // first_write_index is already past the tail, the ordinary extend
        // case. The append is Rust; only the per-entry reads of the wire
        // payload are kernels.
        core.raft_log_.truncate_from(first_write_index);
        out.note_log_write(first_write_index);  // [fix, F21] the log from here is rewritten
        assert(core.raft_log_.spec_last_index() == first_write_index - 1);
        proof { trunc = core.raft_log_.view(); }  // [M12]
        let ghost marked = out.notes();  // [M12] P2
        // [move, M1, M11] WireBatch::append_into's loop, in the core: each
        // entry from first_write_index on is materialized from the payload
        // (one handle clone) and appended, in index order.
        let mut k: u64 = 0;
        while k < decoded_count  // [move, M1, M11]
            invariant
                out.notes() == marked,  // [M12] P2
                core.inv(),
                leader_prev_log_index as int + decoded_count < raft_index_limit(),
                leader_prev_log_index < first_write_index,
                first_write_index as int <= leader_prev_log_index as int + decoded_count,
                k <= decoded_count,
                // the tail: the write point less one, until the batch passes it
                core.raft_log_.spec_last_index() == (if leader_prev_log_index as int + k
                    < first_write_index as int - 1 { first_write_index as int - 1 }
                    else { leader_prev_log_index as int + k }),
                // [M12] the log: cut at the write point, then the batch's
                // entries from there
                decoded_count as int == wire.spec_entries().len(),
                core.raft_log_.view() == trunc + wire.spec_entries().subrange(
                    first_write_index as int - leader_prev_log_index as int - 1,
                    if (k as int) < first_write_index as int - leader_prev_log_index as int - 1 {
                        first_write_index as int - leader_prev_log_index as int - 1
                    } else {
                        k as int
                    }),
                // [Part B] the base and the prefix stay
                core.raft_log_.spec_base() == pre.raft_log_.spec_base(),
                core.raft_log_.spec_prefix() == pre.raft_log_.spec_prefix(),
            decreases decoded_count - k,
        {
            let index: u64 = raft_server_append_sent_end(leader_prev_log_index, k + 1);  // [move, M1, M11]
            if index >= first_write_index {
                let ghost before = core.raft_log_.view();
                let appended: u64 = core.raft_log_.append(wire.entry_at(k));  // [move, M1, M11]
                runtime_assert(appended == index);  // [move, M10]
                proof {
                    let f0 = first_write_index as int - leader_prev_log_index as int - 1;
                    assert(wire.spec_entries().subrange(f0, k as int).push(wire.spec_entries()[k as int])
                        =~= wire.spec_entries().subrange(f0, k as int + 1));
                }
            }
            k += 1;
        }
        proof {
            // [M12] P2: the log cut at the first write, then the batch's entries
            let f0 = first_write_index as int - leader_prev_log_index as int - 1;
            crate::coupling::lemma_fold_write(log0, core.raft_log_, (core.snapidx_, core.snapterm_),
                first_write_index, trunc,
                wire.spec_entries().subrange(f0, if (decoded_count as int) < f0 { f0 } else { decoded_count as int }));
        }
    }
    // The append left the log tail where the result rule predicts.
    runtime_assert(core.raft_log_.last_index()
        == raft_server_append_result_last_index(old_last_log_index, accepted_through,
                                                truncate_suffix));  // [move, M10]

    let follower_commit_candidate =
        raft_server_commit_index_clamp(leader_commit_index, accepted_through);
    if raft_server_log_index_above(follower_commit_candidate, core.commit_index_) {
        let old_commit = core.commit_index_;
        core.commit_index_ = follower_commit_candidate;
        // The commit index did not advance past the log tail.
        runtime_assert(core.raft_log_.last_index() >= core.commit_index_);  // [move, M10]
        let new_commit: u64 = core.commit_index_;
        out.push(CoreAction::apply_range(old_commit, new_commit));  // [move, M3]
    }

    *follower_append_ok = 1;
    *follower_current_term = core.current_term_;
    // The inclusive end PROVED by this call, not the follower's possibly
    // longer and divergent local suffix. Rejections above report the local
    // tail instead, as a backoff hint.
    *follower_last_log_index = accepted_through;
    report.accepted_ = true;
    proof {


        if crate::append_refinement::native_wf(&pre) {
            let es = wire.spec_entries();
            let f0 = if have_first_write {first_write_index as int-leader_prev_log_index as int-1} else {es.len() as int};
            let offset = leader_prev_log_index as int-pre.snapidx_;
            let old_entries = pre.raft_log_.view();
            pre.raft_log_.lemma_wf_bounds();
            if have_first_write { assert(trunc =~= old_entries.take(offset+f0)); }
            if es.len() > 0 {
                assert(offset >= 0);
                assert forall|j:int| 0 <= j < f0 implies #[trigger] es[j].spec_term()
                    == old_entries[offset+j].spec_term() by {
                    assert(core.decoded_terms_@[j] == es[j].spec_term());
                }
                if have_first_write && offset+f0 < old_entries.len() {
                    assert(old_entries[offset+f0].spec_has_value());
                    assert(old_entries[offset+f0].spec_term() != es[f0].spec_term());
                }
            }
            assert(crate::append_refinement::accepted_log(&pre,core,es,leader_prev_log_index as int,f0));
            assert(crate::append_refinement::accepted_entries(pre.raft_log_.view(),core.raft_log_.view(),pre.snapidx_,pre.raft_log_.spec_last_index(),pre.commit_index_,es,leader_prev_log_index as int,f0));
            assert(exists|first:int| crate::append_refinement::accepted_entries(pre.raft_log_.view(),core.raft_log_.view(),pre.snapidx_,pre.raft_log_.spec_last_index(),pre.commit_index_,es,leader_prev_log_index as int,first));
            assert forall|q:int| 0 <= q < es.len() implies (#[trigger] es[q]).spec_has_value() && es[q].spec_term() >= 1 by {
                assert(core.decoded_terms_@[q] >= 1);
                assert(core.decoded_terms_@[q] == es[q].spec_term());
            }
            let new_entries = core.raft_log_.view();
            assert forall|q:int| 0 <= q < new_entries.len() implies
                (#[trigger] new_entries[q]).spec_has_value() && new_entries[q].spec_term() >= 0 by {
                if have_first_write && q >= offset+f0 {
                    assert(new_entries[q] == es[q-offset]);
                } else { assert(new_entries[q] == old_entries[q]); }
            }
        }
    }
    report
}

} // verus!
