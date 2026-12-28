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
/// One serialized leader observation. An unanswered probe has no age.
/// Snapshot chunks never certify a log prefix. During replay of an older
/// snapshot a peer only answers as a learner once it learns its addition.
#[derive(Clone, Copy)]
pub struct Readiness {
    pub current: u64, pub captured: u64,
    pub reply_age_ns: Option<u128>, pub timeout_ns: u128,
    pub snapshot_required: bool,
    pub admitted: u64,
    pub matched: u64, pub last: u64, pub bytes: u128,
    pub max_entries: u64, pub max_bytes: u64,
}

pub fn learner_ready(p: Readiness) -> (ready: bool)
    ensures ready <==> p.current == p.captured && !p.snapshot_required
        && p.reply_age_ns is Some && p.reply_age_ns->0 < p.timeout_ns
        && p.admitted <= p.matched && p.matched <= p.last
        && p.last as int - p.matched as int <= p.max_entries
        && p.bytes <= p.max_bytes && (p.max_bytes != 0 || p.matched == p.last),
{
    if p.captured != p.current || p.snapshot_required || p.matched < p.admitted || p.matched > p.last {
        return false;
    }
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
