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

// The singleton owns a complete, self-voted prefix. This is driver selection,
// never a restriction on which commands or terms the common reader understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefix {
    pub term: u64, pub vote: u16, pub commit: u64, pub last: u64,
}
pub open spec fn founding(index:u64, voters:usize, member:bool, learners:usize, removed:usize) -> bool {
    index == 0 && voters == 1 && member && learners == 0 && removed == 0
}
pub fn original(index:u64, voters:usize, member:bool, learners:usize, removed:usize) -> (yes:bool)
    ensures yes <==> founding(index, voters, member, learners, removed),
{
    index == 0 && voters == 1 && member && learners == 0 && removed == 0
}
/// Every departed server stays in `removed`, so this says that nobody else has
/// ever been a member. Unlike `founding` it holds across address changes.
pub open spec fn never_shared(voters:usize, member:bool, learners:usize, removed:usize) -> bool {
    voters == 1 && member && learners == 0 && removed == 0
}
pub fn unshared(voters:usize, member:bool, learners:usize, removed:usize) -> (yes:bool)
    ensures yes <==> never_shared(voters, member, learners, removed),
        forall|index:u64| founding(index, voters, member, learners, removed) ==> yes,
{
    voters == 1 && member && learners == 0 && removed == 0
}

pub open spec fn direct_authority(p: Prefix, node: u16, original: bool, cut_term: u64) -> bool {
    original && node != u16::MAX && p.vote == node && p.term > 0
        && p.term == cut_term && p.commit > 0 && p.commit == p.last
}
pub fn direct(p: Prefix, node: u16, original: bool, cut_term: u64) -> (yes: bool)
    ensures yes <==> direct_authority(p, node, original, cut_term),
{
    original && node != u16::MAX && p.vote == node && p.term != 0
        && p.term == cut_term && p.commit != 0 && p.commit == p.last
}

pub open spec fn committed_add(p: Prefix, next: Prefix) -> bool {
    next.vote == p.vote && next.term == p.term && next.commit == p.commit + 1 && next.last == next.commit
}
/// The add is itself a normal, self-quorate append. No truncation, term
/// change or vote reset is part of handing the journal to the event loop.
pub fn handoff(p: Prefix, node: u16, original: bool, applied: u64, applied_term: u64,
               expected: u64, limit: u64) -> (next: Option<Prefix>)
    ensures
        next.is_some() <==> direct_authority(p, node, original, applied_term)
            && applied == p.commit && expected == p.term && p.last < limit,
        next.is_some() ==> committed_add(p, next.unwrap()),
{
    if !direct(p, node, original, applied_term) || applied != p.commit
        || expected != p.term || p.last >= limit {
        return None;
    }
    Some(Prefix { term: p.term, vote: p.vote, commit: p.commit + 1, last: p.last + 1 })
}

pub open spec fn self_elected(p: Prefix, next: Prefix, node: u16) -> bool {
    next.vote == node && next.term == p.term + 1 && next.last == p.last + 1 && next.commit == next.last
}
/// Only a sole voter without learners can take new addresses. One vote is its
/// quorum, so one record can hold an election in a fresh term and the commit
/// of the retained tail plus the new configuration. `pending` is a membership
/// record in that tail, whose servers may already know the old addresses.
pub fn readdress(p: Prefix, node: u16, voters: usize, member: bool, learners: usize,
                 pending: bool, limit: u64) -> (next: Option<Prefix>)
    ensures
        next.is_some() <==> voters == 1 && member && learners == 0 && !pending && node != u16::MAX
            && p.commit <= p.last && p.last < limit && p.term < limit,
        next.is_some() ==> self_elected(p, next.unwrap(), node),
{
    if voters != 1 || !member || learners != 0 || pending || node == u16::MAX
        || p.commit > p.last || p.last >= limit || p.term >= limit {
        return None;
    }
    Some(Prefix { term: p.term + 1, vote: node, commit: p.last + 1, last: p.last + 1 })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recovery { Established, AwaitImage, PublishImage, Refuse }

/// A joining header has no baseline. A selected image is the atomic evidence
/// that the original baseline was learned, including a legitimately zero one.
pub open spec fn recovery(joining: bool, has_image: bool, empty_data: bool,
                          empty_log: bool, matches: bool) -> Recovery {
    if joining && !has_image {
        if empty_log && empty_data { Recovery::AwaitImage } else { Recovery::Refuse }
    } else if matches { Recovery::Established }
    else if joining && empty_data { Recovery::PublishImage }
    else { Recovery::Refuse }
}

pub fn recover_origin(joining: bool, has_image: bool, empty_data: bool,
                      empty_log: bool, matches: bool) -> (r: Recovery)
    ensures
        r == recovery(joining, has_image, empty_data, empty_log, matches),
        r == Recovery::AwaitImage <==> joining && !has_image && empty_data && empty_log,
        r == Recovery::PublishImage <==> joining && has_image && empty_data && !matches,
        r == Recovery::Established <==> matches && (!joining || has_image),
        r != Recovery::Refuse ==> matches || joining && empty_data,
        joining && !has_image ==> r == Recovery::AwaitImage || r == Recovery::Refuse,
{
    if joining && !has_image {
        if empty_data && empty_log { Recovery::AwaitImage } else { Recovery::Refuse }
    } else if joining && empty_data && !matches {
        Recovery::PublishImage
    } else if matches {
        Recovery::Established
    } else {
        Recovery::Refuse
    }
}

pub open spec fn replayable(r: Recovery, applied: u64, commit: u64) -> bool {
    r != Recovery::Refuse && applied <= commit
        && (r == Recovery::Established || applied == 0)
        && (r != Recovery::AwaitImage || commit == 0)
}
pub fn may_replay(r: Recovery, applied: u64, commit: u64) -> (yes: bool)
    ensures yes <==> replayable(r, applied, commit),
{
    match r {
        Recovery::Refuse => false,
        Recovery::AwaitImage => applied == 0 && commit == 0,
        Recovery::PublishImage => applied == 0,
        Recovery::Established => applied <= commit,
    }
}
pub open spec fn accepts(eligible: bool, waiting: bool, snapshot: bool, matches: bool) -> bool {
    eligible && (if waiting { snapshot } else { matches })
}
pub fn receive(eligible: bool, waiting: bool, snapshot: bool, matches: bool) -> (yes: bool)
    ensures yes <==> accepts(eligible, waiting, snapshot, matches),
        yes && !snapshot ==> !waiting && matches,
{
    eligible && (if waiting { snapshot } else { matches })
}
#[derive(Clone, Copy)]
pub struct ImageAuthority {
    pub sender_voter: bool,
    pub addressed_learner: bool,
    pub group: u64,
    pub offered_group: u64,
    pub same_origin: bool,
    pub membership: u64,
    pub offered_membership: u64,
    pub cut: u64,
}
pub open spec fn authorized(a: ImageAuthority) -> bool {
    a.sender_voter && a.addressed_learner && a.group == a.offered_group && a.same_origin
        && 0 < a.membership <= a.cut && a.membership == a.offered_membership
}
pub fn join_image(a: ImageAuthority) -> (yes: bool)
    ensures yes <==> authorized(a),
{
    a.sender_voter && a.addressed_learner && a.group == a.offered_group && a.same_origin
        && a.membership != 0 && a.membership <= a.cut && a.membership == a.offered_membership
}
}
