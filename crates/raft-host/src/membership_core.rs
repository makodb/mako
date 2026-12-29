//! Single-member membership policy and quorum facts.
use vstd::prelude::*;
verus! {
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal { Unavailable, NotLeader, Pending }
#[derive(Clone, Copy)]
pub struct Admission {
    pub healthy: bool, pub maintenance: bool, pub leader: bool,
    pub current: u64, pub requested: u64, pub committed_term: u64,
    pub pending: bool, pub last: u64,
}
pub open spec fn enabled(a: Admission) -> bool {
    a.healthy && !a.maintenance && a.leader && a.current == a.requested
        && a.committed_term == a.current && !a.pending
}
pub fn admit(a: Admission) -> (r: Option<Refusal>)
    ensures r == None <==> enabled(a),
        r == Some(Refusal::Unavailable) <==> !a.healthy || a.maintenance,
        r == None ==> !a.pending && a.committed_term == a.current,
{
    if !a.healthy || a.maintenance { return Some(Refusal::Unavailable); }
    if !a.leader || a.current != a.requested { return Some(Refusal::NotLeader); }
    if a.committed_term != a.current || a.pending { return Some(Refusal::Pending); }
    None
}
pub fn learner_reply(leader: bool, captured: u64, current: u64, reply: u64,
    accepted: bool, end: u64, last: u64) -> (yes: bool)
    ensures yes <==> leader && captured == current && reply == current && accepted && end <= last,
{ leader && captured == current && reply == current && accepted && end <= last }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install { Apply, Replay, Reject }
pub fn install(current:u64, next:u64, identical:bool) -> (result:Install)
    ensures result == Install::Apply <==> next > current && !identical,
        result == Install::Replay <==> next >= current && identical,
        result == Install::Reject <==> next < current || next == current && !identical,
{
    if next < current { Install::Reject }
    else if identical { Install::Replay }
    else if next == current { Install::Reject }
    else { Install::Apply }
}
/// Whether a learner still needs a snapshot or has one on its way.
/// `compacted` is the last index this leader dropped from its log, or will
/// drop once the checkpoint it is creating completes. `next` is the next index
/// to send, zero when even the learner's own tip conflicts.
pub open spec fn needs_snapshot(compacted: u64, next: u64, matched: u64, installing: bool) -> bool {
    installing || next <= compacted || matched < compacted
}
pub fn snapshot_required(compacted: u64, next: u64, matched: u64, installing: bool) -> (yes: bool)
    ensures yes <==> needs_snapshot(compacted, next, matched, installing),
{ installing || next <= compacted || matched < compacted }

/// Whether a member may confirm an append its log accepted. A learner stays
/// silent while it installs a snapshot, so that no leader counts it as ready,
/// not even one elected after the installation started. A voter always answers.
pub fn confirms_append(accepted: bool, installing: bool, voter: bool) -> (yes: bool)
    ensures yes <==> accepted && (voter || !installing),
{ accepted && (voter || !installing) }

/// One serialized leader observation. An unanswered probe has no age.
/// Snapshot chunks never certify a log prefix. During replay of an older
/// snapshot a peer only answers as a learner once it learns its addition.
#[derive(Clone, Copy)]
pub struct Readiness {
    pub current: u64, pub captured: u64,
    pub reply_age_ns: Option<u128>, pub timeout_ns: u128,
    pub compacted: u64, pub next: u64, pub installing: bool,
    pub admitted: u64,
    pub matched: u64, pub last: u64, pub bytes: u128,
    pub max_entries: u64, pub max_bytes: u64,
}

pub fn learner_ready(p: Readiness) -> (ready: bool)
    ensures
        // No gap, however small, makes up for a missing snapshot.
        needs_snapshot(p.compacted, p.next, p.matched, p.installing) ==> !ready,
        ready <==> p.current == p.captured
        && !p.installing && p.next > p.compacted && p.matched >= p.compacted
        && p.reply_age_ns is Some && p.reply_age_ns->0 < p.timeout_ns
        && p.admitted <= p.matched && p.matched <= p.last
        && p.last as int - p.matched as int <= p.max_entries
        && p.bytes <= p.max_bytes && (p.max_bytes != 0 || p.matched == p.last),
{
    if p.captured != p.current || p.matched < p.admitted || p.matched > p.last {
        return false;
    }
    if snapshot_required(p.compacted, p.next, p.matched, p.installing) { return false; }
    let age = match p.reply_age_ns {
        Some(age) => age,
        None => return false,
    };
    // A zero byte limit requires an exact match even for empty commands.
    age < p.timeout_ns
        && p.last - p.matched <= p.max_entries
        && p.bytes <= p.max_bytes as u128
        && (p.max_bytes > 0 || p.last == p.matched)
}

}
