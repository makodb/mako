//! Proof-only membership sets and adjacent quorum facts.
use vstd::prelude::*;
verus! {
pub open spec fn majority(q: Set<u16>, voters: Set<u16>) -> bool {
    voters.len() > 0 && q.subset_of(voters)
        && 2*q.len() > voters.len()
}
pub open spec fn adjacent(a: Set<u16>, b: Set<u16>) -> bool {
    a == b || (exists |id:u16| !a.contains(id) && b == a.insert(id))
        || (exists |id:u16| !b.contains(id) && a == b.insert(id))
}
pub proof fn adjacent_majorities_intersect(a:Set<u16>, b:Set<u16>, qa:Set<u16>, qb:Set<u16>)
    requires majority(qa,a), majority(qb,b), adjacent(a,b),
    ensures !qa.intersect(qb).is_empty(),
{
    let all = a.union(b);
    if a == b { assert(all =~= a); }
    else if exists |id:u16| !a.contains(id) && b == a.insert(id) {
        let id = choose |id:u16| !a.contains(id) && b == a.insert(id);
        assert(all =~= b);
        assert(b.len() == a.len()+1);
    } else {
        let id = choose |id:u16| !b.contains(id) && a == b.insert(id);
        assert(all =~= a);
        assert(a.len() == b.len()+1);
    }
    assert(qa.union(qb).subset_of(all));
    vstd::set_lib::lemma_len_subset(qa.union(qb),all);
    vstd::set_lib::lemma_len_union(qa,qb);
    if qa.intersect(qb).is_empty() {
        assert(qa.intersect(qb).len() == 0);
        vstd::set_lib::lemma_set_disjoint_iff_empty_intersection(qa,qb);
        vstd::set_lib::lemma_set_disjoint_lens(qa,qb);
        assert(qa.len()+qb.len() <= all.len());
        assert(false);
    }
}

pub ghost struct Members { pub voters:Set<u16>, pub learners:Set<u16>, pub removed:Set<u16> }
pub ghost enum Change { Add(u16), Promote(u16), Remove(u16) }
pub open spec fn wf(m:Members) -> bool {
    !m.voters.is_empty()
        && m.voters.disjoint(m.learners) && m.voters.disjoint(m.removed) && m.learners.disjoint(m.removed)
}
pub open spec fn next(a:Members,b:Members,c:Change) -> bool {
    match c {
        Change::Add(id) => !a.voters.contains(id) && !a.learners.contains(id) && !a.removed.contains(id)
            && b == (Members {learners:a.learners.insert(id),..a}),
        Change::Promote(id) => a.learners.contains(id)
            && b == (Members {voters:a.voters.insert(id),learners:a.learners.remove(id),..a}),
        Change::Remove(id) => (a.voters.contains(id) || a.learners.contains(id))
            && !a.voters.remove(id).is_empty()
            && b == (Members {voters:a.voters.remove(id),learners:a.learners.remove(id),removed:a.removed.insert(id)}),
    }
}
pub proof fn change_preserves_membership(a:Members,b:Members,c:Change)
    requires wf(a),next(a,b,c),
    ensures wf(b),adjacent(a.voters,b.voters),a.removed.subset_of(b.removed),
{
    match c {
        Change::Add(id) => {},
        Change::Promote(id) => { assert(!a.voters.contains(id)); },
        Change::Remove(id) => {
            if a.voters.contains(id) { assert(a.voters =~= b.voters.insert(id)); }
            else { assert(a.voters =~= b.voters); }
        },
    }
}
pub proof fn successor_election_intersects_commit(a:Members,b:Members,c:Change,committed:Set<u16>,votes:Set<u16>)
    requires wf(a),next(a,b,c),majority(committed,a.voters),majority(votes,b.voters),
    ensures exists|v:u16| committed.contains(v) && votes.contains(v),
{
    change_preserves_membership(a,b,c);
    adjacent_majorities_intersect(a.voters,b.voters,committed,votes);
    let v = choose|v:u16| committed.intersect(votes).contains(v);
    assert(committed.contains(v) && votes.contains(v));
}
}
