//! Single-member membership policy and quorum facts.
use vstd::prelude::*;
verus! {
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal { Unavailable, NotLeader, Pending, LearnerBehind }
#[derive(Clone, Copy)]
pub struct Admission {
    pub healthy: bool, pub maintenance: bool, pub leader: bool,
    pub current: u64, pub requested: u64, pub committed_term: u64,
    pub pending: bool, pub promote: bool, pub learner_term: u64,
    pub matched: u64, pub last: u64,
}
pub open spec fn enabled(a: Admission) -> bool {
    a.healthy && !a.maintenance && a.leader && a.current == a.requested
        && a.committed_term == a.current && !a.pending
        && (!a.promote || a.learner_term == a.current && a.matched >= a.last)
}
pub fn admit(a: Admission) -> (r: Option<Refusal>)
    ensures r == None <==> enabled(a),
        r == Some(Refusal::Unavailable) <==> !a.healthy || a.maintenance,
        r == None ==> !a.pending && a.committed_term == a.current,
{
    if !a.healthy || a.maintenance { return Some(Refusal::Unavailable); }
    if !a.leader || a.current != a.requested { return Some(Refusal::NotLeader); }
    if a.committed_term != a.current || a.pending { return Some(Refusal::Pending); }
    if a.promote && (a.learner_term != a.current || a.matched < a.last) { return Some(Refusal::LearnerBehind); }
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
pub fn learner_ready(current:u64, captured:u64, matched:u64, last:u64) -> (ready:bool)
    ensures ready <==> current == captured && matched >= last,
{ current == captured && matched >= last }

}
