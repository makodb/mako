#!/usr/bin/env python3
"""Isolated Raft component proofs, imported-spec qualification and semantic controls.

Run inside the build container. Use the checked-in, checksummed source archive
or --spec-repo as an immutable Git object cache. Reconstruct the base plus patches and
verify the pure Raft specification before importing it. This gate is separate
from the 300-second upper-layer development gate.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import io
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import zipfile

import upper_check as upper
from verus import verus_gate

ROOT = Path(__file__).resolve().parents[1]
BASE = '1bb2f1429b41102cd5ff28973c949fca9dc825bb'
BASE_ARCHIVE_SHA = 'c2717ad28772f7f66e463b17d393a04a6980ae3511becc9e1c4db7a323a3f360'
SPEC = ROOT/'src/deptran/raft/verus/spec'
CORE = ROOT/'src/deptran/raft/core/src'
HOST = ROOT/'crates/raft-host'

# label, component, file, exact body mutation, replacement, module, function.
CONTROLS = [
    ('pending-change', 'host', 'src/membership_core.rs',
     'a.committed_term != a.current || a.pending', 'a.committed_term != a.current',
     'membership_core', 'admit'),
    ('current-term-commit', 'host', 'src/membership_core.rs',
     'a.committed_term != a.current || a.pending', 'a.pending', 'membership_core', 'admit'),
    ('promotion-term', 'host', 'src/membership_core.rs',
     'p.captured != p.current || ', '', 'membership_core', 'learner_ready'),
    ('promotion-prefix', 'host', 'src/membership_core.rs',
     'p.last - p.matched <= p.max_entries', 'true', 'membership_core', 'learner_ready'),
    ('promotion-bytes', 'host', 'src/membership_core.rs',
     'p.bytes <= p.max_bytes as u128', 'true', 'membership_core', 'learner_ready'),
    ('promotion-unanswered', 'host', 'src/membership_core.rs',
     'None => return false,', 'None => 0,', 'membership_core', 'learner_ready'),
    ('promotion-offline', 'host', 'src/membership_core.rs',
     'age < p.timeout_ns', 'true', 'membership_core', 'learner_ready'),
    ('promotion-snapshot', 'host', 'src/membership_core.rs',
     'if snapshot_required(p.compacted, p.next, p.matched, p.installing) { return false; }', '',
     'membership_core', 'learner_ready'),
    ('snapshot-installing', 'host', 'src/membership_core.rs',
     '{ installing || next <= compacted || matched < compacted }',
     '{ next <= compacted || matched < compacted }', 'membership_core', 'snapshot_required'),
    ('snapshot-rejected-probe', 'host', 'src/membership_core.rs',
     '{ installing || next <= compacted || matched < compacted }',
     '{ installing || matched < compacted }', 'membership_core', 'snapshot_required'),
    ('snapshot-compacted-prefix', 'host', 'src/membership_core.rs',
     '{ installing || next <= compacted || matched < compacted }',
     '{ installing || next <= compacted }', 'membership_core', 'snapshot_required'),
    ('learner-confirms-while-installing', 'host', 'src/membership_core.rs',
     '{ accepted && (voter || !installing) }', '{ accepted }', 'membership_core', 'confirms_append'),
    ('promotion-before-admission', 'host', 'src/membership_core.rs',
     'p.matched < p.admitted || ', '', 'membership_core', 'learner_ready'),
    ('promotion-expired-at-timeout', 'host', 'src/membership_core.rs',
     'age < p.timeout_ns', 'age <= p.timeout_ns', 'membership_core', 'learner_ready'),
    ('promotion-entry-boundary', 'host', 'src/membership_core.rs',
     'p.last - p.matched <= p.max_entries', 'p.last - p.matched < p.max_entries',
     'membership_core', 'learner_ready'),
    ('promotion-byte-boundary', 'host', 'src/membership_core.rs',
     'p.bytes <= p.max_bytes as u128', 'p.bytes < p.max_bytes as u128',
     'membership_core', 'learner_ready'),
    ('promotion-entry-over-limit', 'host', 'src/membership_core.rs',
     'p.last - p.matched <= p.max_entries', '(p.last - p.matched) as u128 <= p.max_entries as u128 + 1',
     'membership_core', 'learner_ready'),
    ('promotion-byte-over-limit', 'host', 'src/membership_core.rs',
     'p.bytes <= p.max_bytes as u128', 'p.bytes <= p.max_bytes as u128 + 1',
     'membership_core', 'learner_ready'),
    ('promotion-zero-byte-limit', 'host', 'src/membership_core.rs',
     '&& (p.max_bytes > 0 || p.last == p.matched)', '', 'membership_core', 'learner_ready'),
    # The former exact-only policy checked both the term and the full
    # prefix. Keep those controls specific to exact mode as well.
    ('promotion-exact-term', 'host', 'src/membership_core.rs',
     'p.captured != p.current || ',
     '(p.max_entries != 0 && p.max_bytes != 0 && p.captured != p.current) || ',
     'membership_core', 'learner_ready'),
    ('promotion-zero-entry-limit', 'host', 'src/membership_core.rs',
     'p.last - p.matched <= p.max_entries',
     '(p.max_entries == 0 || p.last - p.matched <= p.max_entries)',
     'membership_core', 'learner_ready'),
    ('learner-reply-term', 'host', 'src/membership_core.rs',
     '{ leader && captured == current && reply == current && accepted && end <= last }',
     '{ leader && captured == current && accepted && end <= last }', 'membership_core', 'learner_reply'),
    ('conflicting-replay', 'host', 'src/membership_core.rs',
     'else if next == current { Install::Reject }', 'else if next == current { Install::Replay }',
     'membership_core', 'install'),
    ('singleton-history', 'host', 'src/membership_core.rs',
     'unshared && node != u16::MAX && p.vote == node && p.term != 0',
     'node != u16::MAX && p.vote == node && p.term != 0', 'membership_core', 'direct'),
    ('singleton-uncommitted-tail', 'host', 'src/membership_core.rs',
     'p.commit != 0 && p.commit == p.last', 'p.commit != 0', 'membership_core', 'direct'),
    ('handoff-applied', 'host', 'src/membership_core.rs',
     '|| applied != p.commit', '|| false', 'membership_core', 'handoff'),
    ('handoff-stale-term', 'host', 'src/membership_core.rs',
     '|| expected != p.term || p.last >= limit', '|| p.last >= limit', 'membership_core', 'handoff'),
    ('handoff-vote', 'host', 'src/membership_core.rs',
     'vote: p.vote, commit: p.commit + 1', 'vote: u16::MAX, commit: p.commit + 1',
     'membership_core', 'handoff'),
    ('handoff-term', 'host', 'src/membership_core.rs',
     'Some(Prefix { term: p.term,', 'Some(Prefix { term: 1,', 'membership_core', 'handoff'),
    ('handoff-commit', 'host', 'src/membership_core.rs',
     'commit: p.commit + 1, last: p.last + 1', 'commit: p.commit, last: p.last + 1',
     'membership_core', 'handoff'),
    ('first-add-not-leader', 'host', 'src/membership_core.rs',
     'leader && healthy && index == expected', 'healthy && index == expected',
     'membership_core', 'may_request_first'),
    ('first-add-failed', 'host', 'src/membership_core.rs',
     'leader && healthy && index == expected', 'leader && index == expected',
     'membership_core', 'may_request_first'),
    ('first-add-stale-index', 'host', 'src/membership_core.rs',
     'leader && healthy && index == expected', 'leader && healthy',
     'membership_core', 'may_request_first'),
    ('first-add-founding-only', 'host', 'src/membership_core.rs',
     'leader && healthy && index == expected', 'leader && healthy && index == expected && index == 0',
     'membership_core', 'may_request_first'),
    ('unshared-history', 'host', 'src/membership_core.rs',
     '{\n    voters == 1 && member && learners == 0 && removed == 0\n}\n\npub open spec fn direct_authority',
     '{\n    voters == 1 && member && learners == 0\n}\n\npub open spec fn direct_authority', 'membership_core', 'unshared'),
    ('unshared-learner', 'host', 'src/membership_core.rs',
     '{\n    voters == 1 && member && learners == 0 && removed == 0\n}\n\npub open spec fn direct_authority',
     '{\n    voters == 1 && member && removed == 0\n}\n\npub open spec fn direct_authority', 'membership_core', 'unshared'),
    ('first-learner-rebind', 'host', 'src/membership_core.rs',
     '&& (!b.published || b.unchanged)', '', 'membership_core', 'may_bind_first'),
    ('first-learner-address', 'host', 'src/membership_core.rs',
     'b.address && b.endpoint && (!b.published', 'b.endpoint && (!b.published', 'membership_core', 'may_bind_first'),
    ('first-learner-endpoint', 'host', 'src/membership_core.rs',
     'b.endpoint && (!b.published', '(!b.published', 'membership_core', 'may_bind_first'),
    ('first-learner-shared', 'host', 'src/membership_core.rs',
     'b.unshared && b.address && b.endpoint && (!b.published',
     'b.address && b.endpoint && (!b.published', 'membership_core', 'may_bind_first'),
    ('readdress-learner', 'host', 'src/membership_core.rs',
     'if voters != 1 || !member || learners != 0 || pending', 'if voters != 1 || !member || pending',
     'membership_core', 'readdress'),
    ('readdress-pending', 'host', 'src/membership_core.rs',
     'if voters != 1 || !member || learners != 0 || pending', 'if voters != 1 || !member || learners != 0',
     'membership_core', 'readdress'),
    ('readdress-term', 'host', 'src/membership_core.rs',
     'Some(Prefix { term: p.term + 1, vote: node,', 'Some(Prefix { term: p.term, vote: node,',
     'membership_core', 'readdress'),
    ('readdress-vote', 'host', 'src/membership_core.rs',
     'Some(Prefix { term: p.term + 1, vote: node,', 'Some(Prefix { term: p.term + 1, vote: p.vote,',
     'membership_core', 'readdress'),
    ('readdress-tail', 'host', 'src/membership_core.rs',
     'commit: p.last + 1, last: p.last + 1', 'commit: p.commit + 1, last: p.last + 1',
     'membership_core', 'readdress'),
    ('campaign-omits-tail', 'host', 'verification/host_membership.rs',
     'last_log_index:s.log.len() as int,', 'last_log_index:s.commit_index,',
     'host_membership', 'sole_voter_election'),
    ('move-commits-one', 'host', 'verification/host_membership.rs',
     'commit_index:s.log.len() as int + 1,', 'commit_index:s.commit_index + 1,',
     'host_membership', 'sole_voter_append_and_commit'),
    ('move-disables-first-add', 'host', 'verification/host_membership.rs',
     'let unshared = policy::never_shared(1,true,0,removed);',
     'let unshared = policy::founding(q.commit,1,true,0,removed);',
     'host_membership', 'readdress_recovery'),
    ('handoff-restores-direct', 'host', 'verification/host_membership.rs',
     'policy::never_shared(1,true,if persisted {1usize} else {0usize},0)',
     'policy::never_shared(1,true,0,0)', 'host_membership', 'handoff_recovery'),
    ('empty-replica-append', 'host', 'src/membership_core.rs',
     '{\n    eligible && (if waiting { snapshot } else { matches })\n}\n#[derive(Clone, Copy)]',
     '{\n    eligible && (snapshot || matches)\n}\n#[derive(Clone, Copy)]', 'membership_core', 'receive'),
    ('learner-preloaded', 'host', 'src/membership_core.rs',
     'if empty_data && empty_log { Recovery::AwaitImage }', 'if empty_log { Recovery::AwaitImage }',
     'membership_core', 'recover_origin'),
    ('learner-unpublished', 'host', 'src/membership_core.rs',
     'Recovery::PublishImage => applied == 0,', 'Recovery::PublishImage => true,',
     'membership_core', 'may_replay'),
    ('learner-group', 'host', 'src/membership_core.rs',
     'a.group == a.offered_group && a.same_origin\n        && a.membership != 0',
     'a.same_origin\n        && a.membership != 0', 'membership_core', 'join_image'),
    ('learner-recipient', 'host', 'src/membership_core.rs',
     'a.addressed_learner && a.group == a.offered_group && a.same_origin\n        && a.membership != 0',
     'a.group == a.offered_group && a.same_origin\n        && a.membership != 0', 'membership_core', 'join_image'),
    ('learner-cut', 'host', 'src/membership_core.rs',
     'a.membership != 0 && a.membership <= a.cut', 'a.membership != 0', 'membership_core', 'join_image'),
    ('learner-baseline', 'host', 'src/membership_core.rs',
     'a.same_origin\n        && a.membership != 0', 'a.membership != 0', 'membership_core', 'join_image'),
    ('install-progress-identity', 'core', 'membership.rs',
     'self.peers_.accept_through(o, progress[k].matched, true, progress[k].next);',
     'self.peers_.accept_through(o, progress[0].matched, true, progress[k].next);',
     'membership', 'RaftCore::install_voters'),
    ('removed-leader', 'core', 'membership.rs',
     'if !self.gated_ { self.is_leader_ = false; }', 'if false { self.is_leader_ = false; }',
     'membership', 'RaftCore::install_voters'),
    ('stale-read-authority', 'core', 'membership.rs',
     'self.read_quorum_confirmed_term_ = 0;', '', 'membership', 'RaftCore::install_voters'),
    ('removal-shares-uncommitted', 'core', 'membership.rs',
     'let index = self.commit_index_;', 'let index = self.raft_log_.last_index();',
     'membership', 'RaftCore::share_commit'),
    ('removal-wrong-prefix', 'core', 'membership.rs',
     'if !same_prefix || self.is_leader_', 'if self.is_leader_', 'membership', 'RaftCore::learn_commit'),
    ('removal-leader-learns', 'core', 'membership.rs',
     '|| self.is_leader_ || info.term', '|| info.term', 'membership', 'RaftCore::learn_commit'),
    ('removal-unobserved-term', 'core', 'membership.rs',
     '|| info.term > self.current_term_', '', 'membership', 'RaftCore::learn_commit'),
    ('removal-duplicate', 'core', 'membership.rs',
     '|| info.index <= self.commit_index_', '|| info.index < self.commit_index_',
     'membership', 'RaftCore::learn_commit'),
    ('removal-wrong-term', 'core', 'membership.rs',
     'if entry.term() as u64 != info.entry_term', 'if false', 'membership', 'RaftCore::learn_commit'),
    ('removal-lost-persistence', 'core', 'membership.rs',
     'out.finish_persist(true, self.current_term_, self.vote_for_, info.index);', '',
     'membership', 'RaftCore::learn_commit'),
    ('saved-vote', 'core', 'node.rs',
     'self.vote_for_ = vote;', 'self.vote_for_ = RAFT_SERVER_INVALID_SITE_ID;',
     'node', 'RaftCore::restore_saved_state'),
    ('ordinal-quorum', 'core', 'membership_coupling.rs',
     'let f = |o:int| core.peer_sites_@[o] as int;', 'let f = |o:int| o;',
     'membership_coupling', 'concrete_commit_quorum'),
    ('same-term-second-vote', 'core', 'node.rs',
     '&& core.vote_for_ != can_id\n    {', '&& false\n    {',
     'node', 'request_vote_effect'),
    ('stale-candidate-log', 'core', 'node.rs',
     'let candidate_log_is_current = raft_server_candidate_log_is_at_least(\n        lst_log_term, curlstterm, lst_log_idx, curlstidx);',
     'let candidate_log_is_current = true;', 'node', 'request_vote_effect'),
    ('proposal-term', 'core', 'node.rs',
     'self.current_term_ as i64, cmd, has_value, is_tpc_commit, kind,',
     '0, cmd, has_value, is_tpc_commit, kind,', 'node', 'RaftCore::append_local'),
    ('committed-append-conflict', 'core', 'node.rs', 'if truncate_suffix\n        && first_write_index <=', 'if false\n        && first_write_index <=', 'node', 'append_entries_effect'),
    ('append-prefix-response', 'core', 'node.rs', '*follower_last_log_index = accepted_through;', '*follower_last_log_index = core.raft_log_.last_index();', 'node', 'append_entries_effect'),
    ('distinct-voter-quorum', 'core', 'node.rs', 'votes.outcome(n_total, timed_out)', 'votes.outcome(1, timed_out)', 'node', 'RaftCore::election_settle'),
    ('current-term-commit-entry', 'core', 'heartbeat.rs', 'if !raft_server_log_entry_is_current_term(', 'if false && !raft_server_log_entry_is_current_term(', 'heartbeat', 'raft_commit_advance'),
    ('snapshot-retained-suffix', 'core', 'node.rs', 'if retain {\n            self.raft_log_.compact_through(index);', 'if false {\n            self.raft_log_.compact_through(index);', 'node', 'RaftCore::install_snapshot'),
    ('snapshot-boundary-term', 'core', 'node.rs', 'return Some((index, e.term()));', 'return Some((index, 0));', 'node', 'RaftCore::snapshot_point'),
    ('first-conflict-term', 'core', 'append_scan.rs', 'incoming_term as u64) {', '0) {', 'append_scan', 'first_conflict'),
    ('outbound-raw-term', 'core', 'send_refinement.rs', 'send.entry_term_=entry.term() as u64;', 'send.entry_term_=0;', 'send_refinement', 'copy_entry'),
    ('outbound-batch-term', 'core', 'send_refinement.rs', 'send.terms_.push(entry.term());', 'send.terms_.push(0);', 'send_refinement', 'copy_entry'),
    ('outbound-command-position', 'core', 'send_refinement.rs', 'let copy=entry.cmd().clone();',
     'let copy=_core.raft_log_.get(_core.raft_log_.base()).unwrap().cmd().clone();', 'send_refinement', 'copy_entry'),
    ('configuration-wire-payload', 'core', 'send_refinement.rs', 'change:meaning(send.cmds_@[j]).1}', 'change:LConfChange::NoChange}', 'send_refinement', 'copied_meaning'),
    ('snapshot-configuration-replay', 'core', 'configuration_replay.rs', 'conf_index:last_conf_index(prefix),..s}', 'conf_index:0,..s}', 'configuration_replay', 'replay_one'),
    ('learner-capture-term', 'core', 'send_capture.rs',
     'entries.push((entry.term() as u64,command));', 'entries.push((0,command));', 'send_capture', 'capture'),
    ('learner-capture-position', 'core', 'send_capture.rs',
     'let command=entry.cmd().clone();', 'let command=core.raft_log_.get(core.raft_log_.base()).unwrap().cmd().clone();',
     'send_capture', 'capture'),
    ('learner-reject-all', 'core', 'send_capture.rs',
     'if !core.is_leader_ || max_entries==0 || next==0', 'if true || max_entries==0 || next==0', 'send_capture', 'capture'),
    ('history-fabricated-reply', 'core', 'history_composition.rs',
     '&&& (a.received is Some ==> rs.network.contains(a.received->0))', '&&& true',
     'history_composition', 'concrete_component_step'),
    ('history-wrong-route', 'core', 'history_composition.rs',
     '\n        &&& glr::protocol::Raft::refinement_proof::state_machine::routed_msg(source(a),target(a),pkt)\n    })', '\n        &&& true\n    })',
     'history_composition', 'concrete_component_step'),
    ('history-false-stutter', 'core', 'history_composition.rs',
     'None=>a.after==a.before && a.sent.len()==0 && a.received is None,',
     'None=>a.sent.len()==0 && a.received is None,', 'history_composition', 'concrete_component_step'),
    ('voter-batch-gap', 'core', 'heartbeat.rs',
     'if !raft_server_log_index_has_successor(idx) {\n                break;\n            }\n            idx += 1;',
     'if !raft_server_log_index_has_successor(idx) {\n                break;\n            }\n            idx += 2;',
     'heartbeat', 'heartbeat_select_payload'),
    ('voter-batch-end', 'core', 'heartbeat.rs',
     'raft_server_append_sent_end(prev_log_index,\n                                                           batched);',
     'raft_server_append_sent_end(prev_log_index, 1);', 'heartbeat', 'heartbeat_select_payload'),
    ('voter-batch-entry-limit', 'core', 'heartbeat.rs',
     'idx <= core.raft_log_.last_index() && batched < max_batch_entries',
     'idx <= core.raft_log_.last_index()', 'heartbeat', 'heartbeat_select_payload'),
    ('voter-batch-byte-limit', 'core', 'heartbeat.rs',
     '&& batch_bytes.saturating_add(entry_bytes) > max_batch_bytes', '&& false',
     'heartbeat', 'heartbeat_select_payload'),
    ('voter-batch-previous-term', 'core', 'heartbeat.rs',
     'send.prev_log_term_ = instance.unwrap().term() as u64;', '',
     'heartbeat', 'heartbeat_tick'),
    ('voter-batch-credit-at-send', 'core', 'heartbeat.rs',
     'send.slot_ = slot;  // [fix, F23]',
     'send.slot_ = slot; core.peers_.accept_through(ord, send.sent_end_index_, false, 0);',
     'heartbeat', 'heartbeat_tick'),
    ('voter-batch-credit-past-end', 'core', 'heartbeat.rs',
     'raft_server_append_acknowledged_through(\n        reply.last_log_index_, sent.end_index_, log_last_index);',
     'raft_server_append_acknowledged_through(\n        reply.last_log_index_, reply.last_log_index_, log_last_index);',
     'heartbeat', 'heartbeat_apply_append_reply'),
    ('voter-batch-partial-credit', 'core', 'heartbeat.rs',
     'if reply.last_log_index_ < sent.end_index_ {', 'if false {',
     'heartbeat', 'heartbeat_apply_append_reply'),
    ('voter-batch-refused-credit', 'core', 'heartbeat.rs',
     'if !reply.status_ {', 'if false {', 'heartbeat', 'heartbeat_apply_append_reply'),
    ('newer-member-lost-persist-note', 'core', 'event.rs',
     'if valid { Some(self.step(ev, out)) } else { None }',
     'if valid { let mut lost = CoreOutput::new(); Some(self.step(ev, &mut lost)) } else { None }',
     'event', 'RaftCore::step_from_member'),
    ('pending-wrong-follower', 'core', 'pending.rs',
     'follower_: follower,', 'follower_: 0,', 'pending', 'PendingAppend::new'),
    ('pending-wrong-end', 'core', 'pending.rs',
     'sent_end_index_: sent_end_index,', 'sent_end_index_: sent_prev_index,',
     'pending', 'PendingAppend::new'),
    ('pending-lost-insert', 'core', 'pending.rs',
     'self.slots_[ordinal] = Some(pending);', 'self.slots_[ordinal] = None;',
     'pending', 'PendingTable::place'),
    ('probe-credits-rejection', 'core', 'progress.rs',
     'self.progress_[ordinal].set_next_index(value);',
     'self.progress_[ordinal].set_next_index(value); self.progress_[ordinal].match_ = value;',
     'progress', 'PeerTable::set_next_index'),
    ('batch-cap-manufactures-match', 'core', 'progress.rs',
     'self.progress_[ordinal].batch_limit_ = entries;',
     'self.progress_[ordinal].batch_limit_ = entries; self.progress_[ordinal].match_ = entries;',
     'progress', 'PeerTable::set_batch_limit'),
    ('voter-batch-slot-peer', 'core', 'heartbeat.rs',
     'self.site_id_, self.term_, self.sent_round_,\n            self.sent_end_index_,',
     '0, self.term_, self.sent_round_,\n            self.sent_end_index_,',
     'heartbeat', 'AppendSend::pending_append'),
    ('voter-batch-slot-end', 'core', 'heartbeat.rs',
     'self.sent_end_index_, self.payload_ !=', 'self.prev_log_index_, self.payload_ !=',
     'heartbeat', 'AppendSend::pending_append'),
    ('voter-batch-slot-prev', 'core', 'heartbeat.rs',
     'self.prev_log_index_, now_us, self.sent_bytes_', 'self.sent_end_index_, now_us, self.sent_bytes_',
     'heartbeat', 'AppendSend::pending_append'),
    ('voter-batch-slot-term', 'core', 'heartbeat.rs',
     'self.term_, self.sent_round_,\n            self.sent_end_index_,',
     '0, self.sent_round_,\n            self.sent_end_index_,',
     'heartbeat', 'AppendSend::pending_append'),
    ('voter-batch-slot-round', 'core', 'heartbeat.rs',
     'self.sent_round_,\n            self.sent_end_index_,',
     '0,\n            self.sent_end_index_,', 'heartbeat', 'AppendSend::pending_append'),
    ('follower-previous-entry', 'core', 'node.rs',
     'let prev_term_ok = leader_prev_log_index == 0 || local_prev_term == leader_prev_log_term;',
     'let prev_term_ok = true;', 'node', 'append_entries_effect'),
    ('follower-previous-gap', 'core', 'node.rs',
     'leader_prev_log_index <= core.raft_log_.last_index() && !compacted_prefix_miss;',
     '!compacted_prefix_miss;', 'node', 'append_entries_effect'),
    ('follower-unsaved-entry', 'core', 'output.rs',
     'self.log_from_ = index;', 'self.log_from_ = if index<u64::MAX {index+1} else {index};',
     'output', 'CoreOutput::note_log_write'),
    ('follower-unsaved-batch', 'core', 'output.rs',
     'log_from_: self.log_from_,', 'log_from_: 0,', 'output', 'CoreOutput::finish_persist'),
    ('term-notice-false-credit', 'core', 'term_refinement.rs',
     'ActionLabel::ShareCommit {commit:0,commit_term:0}', 'ActionLabel::ShareCommit {commit:1,commit_term:0}',
     'term_refinement', 'current_term_notice'),

]


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def inputs():
    paths = list(CORE.glob('*.rs')) + list((HOST/'verification').glob('*.rs'))
    paths += list((HOST/'src').rglob('*.rs')) + [HOST/'Cargo.toml', ROOT/'crates/replica_address.rs']
    paths += list(SPEC.rglob('*.patch')) + [SPEC/'SPEC_VERSION.toml', SPEC/'BASE_SOURCES.json', SPEC/'base-1bb2f142.tar.gz', Path(__file__)]
    paths += [ROOT/p for p in ('scripts/verus/verified_functions.txt', 'scripts/verus/core_trusted.txt',
                               'scripts/verus/verus_gate.py', 'scripts/upper_check.py',
                               'scripts/upper_protocol_proof.py')]
    return {str(p.relative_to(ROOT)): digest(p) for p in sorted(paths)}


# The host half of "no entry counts before its follower saved it". The core
# proves that the persistence note covers every entry an accepted batch adds
# (voter_batch_refinement::accepted_batch_is_saved). These functions must write that note
# to the journal before the reply, in this order.
SAVE_ORDER = [
    ('src/durable.rs', 'readdress',
     ('membership.address_change(cfg)', 'let view = self.log.journal.view();',
      'for row in view.entries(state.hard.commit, view.last())?',
      'pending |= row?.command().first() == Some(&2);',
      'let next = policy::readdress(',
      'membership.learners.len(), pending, raft_core::RAFT_INDEX_LIMIT - 2,',
      'self.checked.check_position(view, machine)?;', 'membership.successor(&members, position)',
      'self.log.journal.persist(Record {',
      'hard: Some(Hard { term: next.term, vote: next.vote, commit: next.commit }),',
      'replace_from: Some(next.last),', 'entries: vec![(next.term, bytes)],',
      'self.checked.membership = members;')),
    ('src/local.rs', 'transfer',
     ('!status.membership.unshared(cfg.node)', 'self.0.needs_cut(&status)',
      'self.0.checkpoint_locked(false, deadline.as_ref().map(|d| d.expires))?;', 'let opened = slot.as_mut()',
      'if !policy::may_request_first(', 'if this.0.needs_cut(&status)', 'let next = policy::handoff(',
      'status.membership.first_learner(next.commit, owner, learner)',
      'status.membership.successor(&members, position)', 'status.is_leader = false;\n                status.leader = None;',
      'this.0.finish_local()?;', 'let mut opened = slot.take()',
      'this.0.cache.take(status.applied.index)?', 'opened.log.journal.materialize(suffix)?',
      'opened.checked.history.for_raft(&opened.log.journal.state)',
      'opened.log.journal.persist(Record {', 'replace_from: Some(next.commit),',
      'entries: vec![(next.term, bytes)],')),
    ('src/durable.rs', 'persist',
     ('output.take_persist()', 'record.replace_from = Some(note.log_from_);',
      'for i in note.log_from_..=core.raft_log_.last_index()', 'self.log.journal.persist(raw)?;', 'Ok(())\n')),
    ('src/lib.rs', 'submit_membership',
     ('limit: limit.clone(),', 'match receiver.recv_timeout(remaining)',
      'Err(error) if limit.cancel() => Err(AdmissionError::Unavailable(',
      'Err(_) => Err(AdmissionError::Unknown),')),
    ('src/runtime.rs', 'handle',
     ('self.admit_membership(term, change, limit, reply)?;', 'if limit.is_some_and(|limit| !limit.admit())',
      'let index = match self.step(', 'let _ = reply.send(Ok(proposal));')),
    ('src/runtime.rs', 'finish_output',
     ('self.disk.persist(&self.core, output, image)?;', 'self.apply_committed_membership()?;', 'self.resolve();')),
    ('src/runtime.rs', 'step',
     ('.step_checked(event, &mut output)', 'self.finish_output(&mut output, image)?;', 'Ok(reply)')),
    ('src/runtime.rs', 'step_member',
     ('return self.step(event, None);', '.step_from_member(event, &mut output)',
      'self.finish_output(&mut output, None)?;', 'Ok(reply)')),
    ('src/runtime.rs', 'inbound',
     ('self.membership.removed.contains(&self.cfg.node)', '&& self.membership.is_voter(sender)',
      '&& envelope.membership_index < self.membership.index', '&& last.index >= self.core.commit_index_',
      'self.core.share_commit().ok_or("missing removal commit")?',
      'let fingerprint = self.disk.cumulative_fingerprint(cut)',
      'token.send(Response::Covered { term: info.term, cut, fingerprint });',
      'self.disk.check_append(&mut previous, fingerprint, &mut batch)',
      'let pressure = self.limit_append(term, previous, &mut batch);',
      'Event::RecvAppendEntries {', 'commit.min(matched)', '.into_append();',
      'token.send(Response::Pressure { term, reason });', 'token.send(Response::Append {')),
    ('src/runtime.rs', 'learn_removal',
     ('!self.membership.is_voter(peer)', 'self.pending_change().is_some_and(|next|',
      'next.index <= cut.index && next.removed.contains(&peer) && next.is_voter(self.cfg.node)',
      'let same_prefix = self.disk.cumulative_fingerprint(cut) == Some(fingerprint);',
      'self.core.learn_commit(info, same_prefix, &mut output)', 'self.finish_output(&mut output, None)?;')),
    ('src/runtime.rs', 'network',
     ('self.core.observe_term(term, false, true, &mut output);',
      'Tag::Vote { campaign, peer: voter } if voter == peer',
      'campaign == self.core.current_term_ && self.core.election_in_progress_',
      'self.campaign.as_ref().is_some_and(|c| c.term == campaign)',
      'return self.learn_removal(peer, term, cut, fingerprint);',
      'if !crate::retention::covered_reply(end, cut.index,',
      'self.disk.cumulative_fingerprint(cut) == Some(fingerprint)')),
    ('src/runtime.rs', 'schedule_apply',
     ('self.log_usage().due()', 'self.learner_checkpoint_floor().is_some_and(|floor| self.applied.index >= floor)',
      '&& !self.waiting_for_promotion(self.applied.index)',
      'self.checkpoint_waiter = Some(mpsc::sync_channel(1).0);',
      'self.core.is_leader_ && self.checkpoint_pinned(self.applied.index)',
      'self.creating = true;', '.send(Application::Create(')),
    ('src/runtime.rs', 'collect_retired',
     ('if !self.retired_images[index].exclusively_retained()', 'self.retired_images.swap_remove(index)',
      'self.queue_retirement(image, Retirement::Superseded)?;')),
    ('src/runtime.rs', 'queue_retirement',
     ('self.retire.send((image, kind))', 'self.retiring += 1;', 'Ok(())')),
    ('src/snapshot.rs', 'retire',
     ('if !self.exclusively_retained()', 'fs::remove_dir_all(&self.directory)',
      'fs.remove_file(&root.join("images").join(', 'fs.sync_dir(&root.join("checkpoints"))',
      'fs.sync_dir(&root.join("images"))', 'checkpoint_point(self.reference.group, "checkpoint.collected")')),
]


def function_body(source, name):
    # Unit test helpers after the first test module may reuse these names.
    production = source.split('\n#[cfg(test)]\n')[0]
    found = re.findall(r'^    (?:pub )?fn '+name+r'\(.*?^    }$', production, re.M | re.S)
    if len(found) != 1:
        raise RuntimeError('review save order: function '+name)
    return found[0]


def save_order(sources):
    for name, function, steps in SAVE_ORDER:
        body = function_body(sources[name], function)
        places = [body.find(step) for step in steps]
        if -1 in places or places != sorted(places) or any(body.count(step) != 1 for step in steps[:-1]):
            raise RuntimeError('review save order: '+name+': '+function)


def audit(manifest):
    # This is drift detection for the reviewed adapter mapping, not a proof of
    # the ordinary Rust I/O implementation. Its contracts are listed in the book.
    if manifest['base_commit'] != BASE[:8] or manifest['verus_version'] != upper.VERSION:
        raise RuntimeError('review the changed specification/verifier pin')
    if manifest['toolchain'] != '1.97.1-x86_64-unknown-linux-gnu':
        raise RuntimeError('review the changed Raft proof toolchain')
    expected = sorted(p.name for p in (SPEC/'patches').glob('*.patch'))
    if manifest['patches'] != expected or len(expected) != 5 or len(manifest['sha256']) != 18:
        raise RuntimeError('review the changed Raft patch/hash manifest')
    import upper_protocol_proof as protocol
    entry = (HOST/'verification/membership.rs').read_text()
    expected_entry = ('pub use glr::protocol; #[path = "../src/membership_core.rs"] '
                      'pub mod membership_core; pub mod membership_model; pub mod host_membership;')
    if ' '.join(re.sub(r'//[^\n]*', '', entry).split()) != expected_entry:
        raise RuntimeError('host proof entry/module mapping drift')
    for path in [HOST/'src/membership_core.rs', HOST/'verification/membership_model.rs',
                 HOST/'verification/host_membership.rs']:
        protocol.audit_file(path, path.read_text())
    callsites = {
        'src/lib.rs': ('mod membership_core;', 'self.wait_until(Instant::now() + timeout)',
            'deadline.is_some_and(|end| Instant::now() >= end)', '.unwrap_or(Err(AdmissionError::Unknown))'),
        'src/local.rs': ('policy::direct(p, node, membership.unshared(node), term)',
            'policy::handoff(\n                opened.prefix(), cfg.node, status.membership.unshared(cfg.node),',
            'if !policy::may_request_first(\n                status.is_leader,\n                status.failure.is_none(),'
            '\n                status.membership.index,\n                expected_index,',
            'status.membership.first_learner(next.commit, owner, learner)',
            'crate::runtime::handoff(', 'opened.readdress(&cfg, &*machine)?;',
            'crate::runtime::resume(', 'opened.checked.replay(', 'cfg.promotion = status.promotion;',
            'deadline.is_some_and(|limit| !limit.admit())',
            'Instant::now() < self.expires && !self.claimed.swap(true, Ordering::AcqRel)'),
        'src/promotion.rs': ('self.submit_membership(term, Some(index), change.clone(), Some(deadline))',
            'if matches!(change, MembershipChange::Promote(_))', 'deadline.saturating_duration_since(Instant::now())'),
        'src/membership.rs': ('crate::membership_core::original(', 'crate::membership_core::unshared(',
            'if !crate::membership_core::may_bind_first(crate::membership_core::FirstBinding {',
            'unshared: self.unshared(owner.id),', 'address: !owner.address.is_empty(),',
            'endpoint: !owner.endpoint.is_empty(),', 'published: saved.is_some_and(|p| !p.address.is_empty()),',
            'unchanged: saved == Some(&owner),'),
        'src/durable.rs': ('policy::readdress(', 'membership.successor(&members, position)',
            'self.history.seal(at.index).ok().map(|s| s.fingerprint)',
            'let local = self.cumulative_fingerprint(at);', 'local != fingerprint',
            'digest = command.ordered(&mut Vec::new())?.fingerprint(*previous, digest);',
            'self.cumulative_fingerprint(*previous)', 'if expected != digest',
            'digest = command.ordered(&mut Vec::new())?.fingerprint(at, digest);'),
        'src/inspection.rs': ('membership_core::recover_origin(', 'membership_core::may_replay(',
            'let applied = machine.recovery_position()?;',
            'if !membership_core::may_replay(self.recovery, applied.index, state.hard.commit)',
            'let mut applied = self.check_position(view, machine)?;',
            'for row in view.entries(state.snap_index, view.last())?',
            'membership.successor(&next, at)', 'let plan = crate::retention::checkpoint_replay(',
            'if plan.restore {', 'for row in view.entries(plan.after, plan.through)?'),
        'src/runtime_membership.rs': ('policy::admit(', 'policy::learner_ready(', 'policy::learner_reply(',
            'Ok(next) => self.handle(Message::Propose {\n                _bytes: None,\n                limit,',
            'if !status.ready {', 'policy::snapshot_required(compacted, p.next, matched, installing_snapshot);',
            'self.core.snapidx_.max(self.core.execute_index_)', 'compacted,\n            next: p.next,',
            'installing: installing_snapshot,',
            '&self.core,\n                if deferred { last + 1 } else { next },\n                self.outbound.limit(peer) as usize,\n                BATCH_BYTES,',
            'reply_age_ns: age.map(|a| a.as_nanos())',
            'timeout_ns: self.cfg.election_timeout.as_nanos()', 'admitted: p.admitted,',
            'max_entries: self.cfg.promotion.max_entries,', 'max_bytes: self.cfg.promotion.max_bytes,',
            'self.learner_log.update(&self.core)?;', 'progress.confirmed_since = Some(started);',
            'if matches!(result, Ok(Response::NeedsSnapshot))', 'progress.minimum_snapshot = self.membership.index;',
            'self.core.snapidx_ < progress.minimum_snapshot', 'p.admitted.max(p.minimum_snapshot).max(self.membership.index)',
            'p.term == self.core.current_term_ && p.next == 0',
            'self.image.is_none() || self.core.snapidx_ < p.minimum_snapshot',
            '&& !self.image_request(p).is_some_and(|floor| cut >= floor)',
            '.filter_map(|(_, p)| self.image_request(p))',
            'progress.wait_until = progress.wait_until.max(deadline);', 'p.wait_until.is_some_and(|end| now < end)',
            'p.matched < cut && p.next > 0 && p.matched >= self.core.snapidx_',
            'now.saturating_duration_since(time) < self.cfg.election_timeout',
            'self.image.clone(), grants.take(peer)', 'progress.matched_bytes = transfer.bytes;',
            'fingerprint: self.disk.cumulative_fingerprint(previous)',
            'fingerprint: self.disk.cumulative_fingerprint(image.reference.position)',
            'p.term != self.core.current_term_ || p.matched < cut',
            'self.confirm_through = if next.voters.len() > self.membership.voters.len()',
            'self.membership.index.max(self.confirm_through)',
            'policy::install(', 'self.core.install_voters(', 'raft_core::send_capture::capture(',
            'raft_core::send_capture::notice(', 'self.membership.successor(&next, position)?;',
            'for index in first..=self.core.commit_index_'),
        'src/runtime.rs': ('opened.readdress(cfg, &*machine)?;', 'policy::receive(', 'policy::join_image(', 'group.start_campaign(false)',
            'envelope.version != crate::wire::VERSION', 'envelope.sync_writes != self.cfg.sync_writes',
            'envelope.recipient != self.cfg.node', 'self.disk.check_append(&mut previous, fingerprint, &mut batch)',
            'self.disk.check_snapshot(position, transfer.fingerprint)', 'self.disk.check_snapshot(p, stream.fingerprint)',
            'self.disk.cumulative_fingerprint(cut) == Some(fingerprint)',
            'self.disk.cumulative_fingerprint(*cut) != Some(*digest)',
            'Response::Pressure { term, .. }', 'Ok(Response::Pressure { reason, .. })',
            'let probe = !covered && start < previous.index && !batch.0.is_empty();',
            'let accepted = accepted != 0 && !probe;',
            'term, accepted: true, last: end, compacted: None, installed: false,',
            'let error = "Raft compacted prefix hint cannot accept an append";',
            'self.core.pending_rpcs_.sent_end_index(slot) != sent_end',
            'self.waiting_for_promotion(self.applied.index)',
            'while let Ok((image, kind)) = retiring.recv()', 'image.retire(&*storage, &root, kind)',
            'self.queue_retirement(image, Retirement::Unpublished)?;',
            'group.retire.send((image, Retirement::Superseded))',
            'completion.send(Message::Retired(result))', 'drop(group.retire);', 'self.incoming != Some(transfer)',
            '&& matches!(request, Request::SnapshotBegin { .. })',
            '.accept(sender, envelope.membership_index, &request)', 'token.send(Response::NeedsSnapshot);',
            'let mut grants = self.reserve_sends();', 'self.replicate_learners(&mut grants);',
            'fingerprint: self.disk.cumulative_fingerprint(previous)',
            'fingerprint: self.disk.cumulative_fingerprint(image.reference.position)',
            '.restore_with_membership_history(', 'self.core.observe_term(',
            'self.core.step::<Batch>(', 'output.finish_persist(', 'self.finish_output(&mut output, None)?;',
            # Voter batches. The core's send theorem holds for any batch, but
            # only with a positive entry limit, which wire.rs asserts when it
            # is compiled. The host keeps the order of the copies and takes each
            # term as voter_batch_refinement::sent_term describes.
            'batching: true,', 'max_batch_entries: BATCH_ENTRIES,',
            'max_batch_bytes: BATCH_BYTES,', 'is_tpc_commit: BATCHABLE,',
            'Batch::of(send.cmds_, &send.terms_, send.entry_term_);',
            # An installing learner cannot vouch for its log. A pending
            # promotion pins entries through the cut it has yet to confirm.
            '!policy::confirms_append(accepted, self.maintenance, voter)',
            'self.core.is_leader_ && self.checkpoint_pinned(self.applied.index)',
            'self.core.pending_rpcs_.sent_term(slot) != sent_term',
            'self.core.pending_rpcs_.follower(slot) != peer',
            'self.core.pending_rpcs_.sent_round(slot) != round',
            'self.probe_after_rejection(previous, cut, last)',
            'self.core.peers_.set_next_index(ordinal, next);',
            'installed: self.membership.index == envelope.membership_index,',
            'self.failure.is_none() && index == self.membership.index',
            'self.core.share_commit()', 'self.core.learn_commit(info, same_prefix, &mut output)',
            'return self.learn_removal(peer, term, cut, fingerprint);',
            'self.membership_confirmed() > self.membership.voters.len() / 2',
            'self.sent_through = self.sent_through.max(end);',
            '&& end >= self.confirmation_index()',
            '|| !batch.valid_entries()',
            'self.confirmed.insert(peer);'),
        'src/outbound.rs': ('entries: BATCH_ENTRIES,', 'limit.entries = count / 2;',
            'if limit.missed {\n                    limit.entries = count / 2;',
            'Ok(Response::Pressure { .. }) if count > 1 => {\n                let limit = self.limits.entry(peer).or_default();\n                limit.entries = count / 2;',
            '(limit.entries * 2).min(BATCH_ENTRIES)', 'self.bytes.reserve(cost)',
            'core.peers_.set_batch_limit(ordinal, limit);'),
        'src/snapshot.rs': ('let id = (term, generation, transfer);', 'id <= last',
            'let (generation, directory) = new_generation(root, position)?;',
            'if matches!(kind, Retirement::Superseded) {\n            let p = self.reference.position;',
            'self.latest != Some((term, generation, transfer))', 'self.active != Some((sender, position))'),
        'src/transport.rs': ('version: wire::VERSION,', 'sync_writes: cfg.sync_writes,',
            'if let Response::SnapshotCurrent { term } = begin {',
            'Message::Network(membership_index, peer.id, tag, result, started)', '*counter = transfer;'),
        'src/wire.rs': ('BATCH_ENTRIES > 0 && BATCH_BYTES + 32 * BATCH_ENTRIES + 1024 < FRAME_LIMIT',
            'const VERSION: u32 = 9;', 'pub recipient: u16,', 'pub sync_writes: bool,',
            'const BATCHABLE: bool = true;', 'true, BATCHABLE, 0, self.size())',
            '.map(|(i, c)| (terms.get(i).map_or(entry_term, |t| *t as u64), c))'),
    }
    for name, sites in callsites.items():
        source = (HOST/name).read_text()
        for site in sites:
            if site not in source:
                raise RuntimeError('review adapter mapping drift: '+name+': '+site)
    sources = {name: (HOST/name).read_text() for name, _, _ in SAVE_ORDER}
    save_order(sources)
    # Negative controls for the order check itself: answering or counting
    # before the save must be noticed.
    for name, function, steps in SAVE_ORDER:
        for step in steps[:-1]:
            body = function_body(sources[name], function)
            moved = body.replace(step, '', 1).rstrip()[:-1] + step + '\n    }'
            try:
                save_order({**sources, name: sources[name].replace(body, moved, 1)})
            except RuntimeError:
                continue
            raise RuntimeError('save order control was not rejected: '+function+': '+step)
    core_entry = (CORE/'lib.rs').read_text()
    for module in ('membership', 'membership_coupling', 'append_scan', 'append_refinement',
                   'batch_refinement', 'election_refinement', 'response_refinement',
                   'snapshot_refinement', 'configuration_replay', 'send_refinement',
                   'send_capture', 'term_refinement', 'history_composition', 'voter_batch_refinement'):
        if not re.search(r'^pub mod '+module+r';$', core_entry, re.M):
            raise RuntimeError('core proof module omitted: '+module)
    return callsites


def bootstrap(spec_repo, timeout):
    """Fetch immutable inputs separately from the timed verification gate."""
    cache = upper.BUILD/'proof-tools'
    cache.mkdir(parents=True, exist_ok=True)
    archive = cache/f'verus-{upper.VERSION}-x86-linux.zip'
    if not archive.exists():
        download = archive.with_suffix('.zip.download')
        subprocess.run(['curl', '--fail', '--location', '--proto', '=https', '--tlsv1.2',
                        f'https://github.com/verus-lang/verus/releases/download/release/{upper.VERSION}/{archive.name}',
                        '--output', str(download)], check=True, timeout=timeout)
        if digest(download) != upper.SHA:
            raise RuntimeError('downloaded verifier digest mismatch')
        download.replace(archive)
    if digest(archive) != upper.SHA:
        raise RuntimeError('Verus archive digest mismatch')
    # CI needs no credentials for the upstream proof repository. Developers
    # may supply a Git object cache instead; its working tree is never trusted.
    if spec_repo is not None:
        subprocess.run(['git', '-C', str(spec_repo), 'cat-file', '-e', BASE+'^{commit}'], check=True)
    source_manifest = json.loads((SPEC/'BASE_SOURCES.json').read_text())
    if source_manifest['base_commit'] != BASE or source_manifest['sha256'] != BASE_ARCHIVE_SHA:
        raise RuntimeError('review the changed baseline source pin')
    if digest(SPEC/source_manifest['archive']) != BASE_ARCHIVE_SHA:
        raise RuntimeError('baseline source archive digest mismatch')
    print('Raft proof inputs ready:', spec_repo or SPEC/source_manifest['archive'], flush=True)


def spec_entry(root):
    modules = ['core', 'local', 'node', 'certs', 'wire', 'outputs']
    return ('#![allow(unused_imports, non_snake_case)]\n'
            '#![verifier::deprecated_postcondition_mut_ref_style(true)]\n'
            'pub mod common { pub mod collections { '
            f'#[path = {json.dumps(str(root/"src/common/collections/sets.rs"))}] pub mod sets; }} }}\n'
            'pub mod protocol {\n'
            f'#[path = {json.dumps(str(root/"src/protocol/Raft/mod.rs"))}] pub mod Raft;\n' +
            ''.join(f'#[path = {json.dumps(str(root/f"src/protocol/ghost_log_{m}.rs"))}] '
                    f'pub mod ghost_log_{m};\n' for m in modules) + '}\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--spec-repo', type=Path, help='optional immutable Git cache instead of the pinned source archive')
    parser.add_argument('--bootstrap', action='store_true', help='fetch pinned inputs, without running proofs')
    parser.add_argument('--cpus', type=int, default=32)
    parser.add_argument('--timeout', type=int, default=600)
    args = parser.parse_args()
    if not (Path('/.dockerenv').exists() or Path('/run/.containerenv').exists()):
        parser.error('run inside the build container')
    if args.cpus < 1 or args.timeout < 1:
        parser.error('cpus and timeout must be positive')
    if args.bootstrap:
        bootstrap(args.spec_repo, args.timeout)
        return
    cpus = min(args.cpus, len(os.sched_getaffinity(0)))
    started = time.monotonic()
    run = upper.BUILD/'raft-membership/runs'/time.strftime('%Y%m%dT%H%M%S')
    run.mkdir(parents=True, exist_ok=False)
    before = inputs()
    report = {'status': 'running', 'cpus': cpus, 'inputs': before, 'steps': {}}

    def invoke(name, command, cwd=ROOT):
        remaining = args.timeout - (time.monotonic() - started)
        if remaining <= 0:
            raise TimeoutError('Raft component proof deadline exceeded')
        result = subprocess.run(command, cwd=cwd, text=True, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, timeout=remaining)
        (run/(name+'.log')).write_text(result.stdout)
        report['steps'][name] = {'returncode': result.returncode}
        return result

    try:
        manifest = tomllib.loads((SPEC/'SPEC_VERSION.toml').read_text())
        archive = upper.BUILD/'proof-tools'/f'verus-{upper.VERSION}-x86-linux.zip'
        if digest(archive) != upper.SHA:
            raise RuntimeError('Verus archive digest mismatch')
        with tempfile.TemporaryDirectory(prefix='mako-membership-') as tmp:
            work = Path(tmp)
            with zipfile.ZipFile(archive) as z:
                z.extractall(work/'tools')
            binary = work/'tools/verus-x86-linux'
            for name in ('verus', 'rust_verify', 'z3'):
                (binary/name).chmod(0o755)
            sysroot = subprocess.check_output(['rustc', '--print', 'sysroot'], text=True).strip()
            os.environ.update(VERUS_USE_RUSTUP='0', VERUS_SYSROOT=sysroot, LD_LIBRARY_PATH=sysroot+'/lib', VERUS_PATH=str(binary/'verus'))
            report['adapter_mapping'] = audit(manifest)
            verify = [str(binary/'verus'), '--sysroot', sysroot, '--edition=2021',
                      '--crate-type=lib', '--num-threads', str(cpus), '--triggers-mode', 'silent']
            spec = work/'spec'
            spec.mkdir()
            # Every baseline source is pinned before the reviewed patch series.
            provenance = json.loads((SPEC/'BASE_SOURCES.json').read_text())
            if provenance['base_commit'] != BASE or provenance['sha256'] != BASE_ARCHIVE_SHA:
                raise RuntimeError('review the changed baseline source pin')
            if args.spec_repo is None:
                source = SPEC/provenance['archive']
                if digest(source) != BASE_ARCHIVE_SHA:
                    raise RuntimeError('baseline source archive digest mismatch')
                packed = source.read_bytes()
            else:
                packed = subprocess.check_output(['git', '-C', str(args.spec_repo), 'archive', BASE], timeout=60)
            with tarfile.open(fileobj=io.BytesIO(packed), mode='r:*') as tar:
                tar.extractall(spec, filter='data')
            for name, expected in provenance['files'].items():
                if digest(spec/name) != expected:
                    raise RuntimeError('baseline source file mismatch: '+name)
            report['baseline'] = provenance
            for patch in manifest['patches']:
                applied = invoke('patch-'+patch, ['git', 'apply', str(SPEC/'patches'/patch)], spec)
                if applied.returncode:
                    raise RuntimeError('cannot apply pinned patch '+patch)
            for name, expected in manifest['sha256'].items():
                if digest(spec/name) != expected:
                    raise RuntimeError('pinned Raft source mismatch: '+name)
            report['spec_sources'] = {str(p.relative_to(spec)): digest(p) for p in sorted((spec/'src').rglob('*.rs'))}
            (spec/'entry.rs').write_text(spec_entry(spec))
            exported = invoke('spec', verify + ['--no-cheating', '--crate-name', 'glr', str(spec/'entry.rs'),
                '--export', str(spec/'glr.vir'), '--compile', '-o', str(spec/'libglr.rlib')])
            upper.validate_proof(exported, minimum=617)
            imports = ['--extern', 'glr='+str(spec/'libglr.rlib'), '--import', 'glr='+str(spec/'glr.vir')]
            core = invoke('core', verify + [str(CORE/'lib.rs'), *imports, '--output-json', '--time-expanded'])
            problems, summary, trusted, new = verus_gate.check(run/'core.log', CORE,
                ROOT/'scripts/verus/verified_functions.txt', ROOT/'scripts/verus/core_trusted.txt')
            report['core'] = {'summary': summary, 'trusted': trusted, 'new_functions': new}
            if core.returncode or problems:
                raise RuntimeError(str(problems))
            result = invoke('host', verify + ['--no-cheating', str(HOST/'verification/membership.rs'), *imports])
            upper.validate_proof(result, minimum=44)

            def control(item):
                label, component, file, old, new, module, function = item
                root = work/label
                if component == 'core':
                    shutil.copytree(CORE, root)
                    entry = root/'lib.rs'
                else:
                    shutil.copytree(HOST/'verification', root/'verification')
                    (root/'src').mkdir()
                    shutil.copyfile(HOST/'src/membership_core.rs', root/'src/membership_core.rs')
                    entry = root/'verification/membership.rs'
                path = root/file
                source = path.read_text()
                if source.count(old) != 1:
                    raise RuntimeError('control mutation is not unique: '+label)
                path.write_text(source.replace(old,new,1))
                result = invoke('control-'+label, verify + [str(entry), *imports,
                    '--verify-only-module', module, '--verify-function', function])
                upper.validate_proof(result, reject=True)
                return label

            with ThreadPoolExecutor(max_workers=min(4,cpus)) as pool:
                report['controls'] = list(pool.map(control, CONTROLS))
        if inputs() != before:
            raise RuntimeError('source changed during qualification')
        report['status'] = 'passed'
    except BaseException as error:
        report.update(status='failed', error=str(error))
        raise
    finally:
        report['elapsed_seconds'] = round(time.monotonic()-started,3)
        (run/'report.json').write_text(json.dumps(report,indent=2)+'\n')
        print(f'Raft membership component proof: {report["status"]}; {run}',flush=True)


if __name__ == '__main__':
    main()
