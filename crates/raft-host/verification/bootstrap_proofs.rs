//! Power loss can preserve the old state or the result of an atomic publication.
//! Steps between those points (including a partial import or a subset of group
//! members) have the same observation at the next open. The adapter must keep
//! the marker until the bound prefix is durable, and exclude other writers.
use super::bootstrap_core::*;
use vstd::prelude::*;

verus! {

pub open spec fn fresh(s: Disk) -> bool {
    !s.marker && s.data is None && s.journal is None && s.applied == 0
}

/// Observable crash invariant. This is independent of the choice of action.
pub open spec fn creating(s: Disk) -> bool {
    if s.journal is None {
        s.applied == 0 && (s.data is None || (s.marker && s.data.unwrap()@.len() > 0))
    } else {
        let j = s.journal.unwrap();
        paired(s) && j.node != u16::MAX && (
            (empty(j) && s.applied == 0 && (s.marker || !s.direct))
            || (s.direct && first(j) && (s.applied == 1 || (s.marker && s.applied == 0)))
        )
    }
}

/// Each successful operation guarantees just one publication. The choice of ID
/// is unconstrained until data publication. No later step can change either ID.
pub open spec fn publish<'a>(s: Disk<'a>, id: &'a [u8], node: u16) -> Disk<'a> {
    match policy(s) {
        Step::Create => Disk { marker: true, ..s },
        Step::ResumeData => Disk { data: Some(id), ..s },
        Step::CreateJournal => Disk { journal: Some(Journal {
            id: s.data.unwrap(), sequence: 0, snapshot: false, entries: 0,
            term: 0, vote: u16::MAX, node, commit: 0, first_term: 0, first_noop: false,
        }), ..s },
        Step::AppendFirst => Disk { journal: Some(Journal {
            sequence: 1, entries: 1, term: 1, vote: s.journal.unwrap().node,
            commit: 1, first_term: 1, first_noop: true, ..s.journal.unwrap()
        }), ..s },
        Step::ApplyFirst => Disk { applied: 1, ..s },
        Step::Finish => Disk { marker: false, ..s },
        Step::Open | Step::Refuse => s,
    }
}

pub open spec fn remaining(s: Disk) -> nat {
    match policy(s) {
        Step::Create => 6,
        Step::ResumeData => 5,
        Step::CreateJournal => 4,
        Step::AppendFirst => 3,
        Step::ApplyFirst => 2,
        Step::Finish => 1,
        Step::Open | Step::Refuse => 0,
    }
}

/// Safety also covers observations that no honest crash could produce.
pub proof fn safety(s: Disk, id: &[u8], node: u16)
    ensures
        policy(s) == Step::Open ==> !s.marker && paired(s),
        s.data is Some && !s.marker ==> policy(s) == Step::Open || policy(s) == Step::Refuse,
        s.data is Some && !s.marker && s.journal is None ==> policy(s) == Step::Refuse,
        policy(s) == Step::Create ==> fresh(s),
        policy(s) == Step::CreateJournal ==> s.marker && s.data is Some
            && s.applied == 0 && s.journal is None,
        policy(s) == Step::AppendFirst ==> paired(s) && s.marker && s.direct
            && s.applied == 0 && empty(s.journal.unwrap()),
        policy(s) == Step::ApplyFirst ==> paired(s) && s.marker && s.direct
            && s.applied == 0 && first(s.journal.unwrap()),
        policy(s) == Step::Finish ==> s.marker && paired(s)
            && (if s.direct { first(s.journal.unwrap()) && s.applied == 1 }
                else { empty(s.journal.unwrap()) && s.applied == 0 }),
        s.data is Some ==> publish(s, id, node).data == s.data,
        s.journal is Some ==> publish(s, id, node).journal.unwrap().id == s.journal.unwrap().id,
        s.journal is Some && !empty(s.journal.unwrap())
            ==> publish(s, id, node).journal == s.journal,
        s.marker && s.journal is Some && !empty(s.journal.unwrap())
            && !(s.direct && first(s.journal.unwrap())) ==> policy(s) == Step::Refuse,
{}

pub proof fn progress(s: Disk, id: &[u8], node: u16)
    requires creating(s), id@.len() > 0, node != u16::MAX,
    ensures
        policy(s) != Step::Refuse,
        creating(publish(s, id, node)),
        policy(s) != Step::Open ==> remaining(publish(s, id, node)) < remaining(s),
        policy(s) == Step::Open ==> !s.marker && paired(s)
            && (if s.direct { first(s.journal.unwrap()) && s.applied == 1 }
                else { empty(s.journal.unwrap()) && s.applied == 0 }),
{}

/// Each bit says whether the attempted publication survived the stop. The next
/// open starts entirely from the surviving observation, even after another stop.
pub open spec fn run<'a>(s: Disk<'a>, id: &'a [u8], node: u16, attempts: Seq<bool>) -> Disk<'a>
    decreases attempts.len(),
{
    if attempts.len() == 0 { s }
    else {
        let next = if attempts[0] { publish(s, id, node) } else { s };
        run(next, id, node, attempts.drop_first())
    }
}

pub open spec fn completed(attempts: Seq<bool>) -> nat
    decreases attempts.len(),
{
    if attempts.len() == 0 { 0 }
    else { (if attempts[0] { 1nat } else { 0nat }) + completed(attempts.drop_first()) }
}

/// An established database (even one with no remaining log) cannot cross
/// back into creation. Repeated refusals leave every observation unchanged.
pub proof fn stable_admission(s: Disk, id: &[u8], node: u16, attempts: Seq<bool>)
    requires (!s.marker && s.data is Some) || policy(s) == Step::Refuse,
    ensures
        policy(s) == Step::Open || policy(s) == Step::Refuse,
        !paired(s) ==> policy(s) == Step::Refuse,
        run(s, id, node, attempts) == s,
    decreases attempts.len(),
{
    safety(s, id, node);
    if attempts.len() != 0 {
        stable_admission(s, id, node, attempts.drop_first());
    }
}

/// No fairness assumption about crashes. Every finite prefix is restartable.
/// Six surviving operations suffice regardless of how many attempts were lost.
pub proof fn repeated_opens(s: Disk, id: &[u8], node: u16, attempts: Seq<bool>)
    requires creating(s), id@.len() > 0, node != u16::MAX,
    ensures
        creating(run(s, id, node, attempts)),
        run(s, id, node, attempts).direct == s.direct,
        run(s, id, node, attempts).data == s.data ||
            (s.data is None && run(s, id, node, attempts).data == Some(id)),
        policy(run(s, id, node, attempts)) != Step::Refuse,
        completed(attempts) >= remaining(s) ==> policy(run(s, id, node, attempts)) == Step::Open,
    decreases attempts.len(),
{
    progress(s, id, node);
    if attempts.len() != 0 {
        let next = if attempts[0] { publish(s, id, node) } else { s };
        repeated_opens(next, id, node, attempts.drop_first());
    }
}

/// Even on an arbitrary (possibly corrupt) input, a restart can never
/// replace an existing authority or change a nonempty journal.
pub proof fn preserve_journal(s: Disk, id: &[u8], node: u16, attempts: Seq<bool>)
    requires s.journal is Some,
    ensures ({
        let old = s.journal.unwrap();
        let new = run(s, id, node, attempts).journal;
        new is Some && new.unwrap().id == old.id && new.unwrap().node == old.node
            && (!empty(old) ==> new == s.journal)
    }),
    decreases attempts.len(),
{
    safety(s, id, node);
    if attempts.len() != 0 {
        let next = if attempts[0] { publish(s, id, node) } else { s };
        preserve_journal(next, id, node, attempts.drop_first());
    }
}

/// An unpublished ID may be chosen again after a power loss. Once an ID
/// survives, every later retry uses that ID even with a different random draw.
pub proof fn restart_from_any_cut(s: Disk, id: &[u8], retry_id: &[u8], node: u16, crashes: Seq<bool>)
    requires fresh(s), id@.len() > 0, retry_id@.len() > 0, node != u16::MAX,
    ensures ({
        let cut = run(s, id, node, crashes);
        let opened = run(cut, retry_id, node, seq![true, true, true, true, true, true]);
        policy(opened) == Step::Open && !opened.marker && paired(opened)
            && opened.data.unwrap()@ == (if cut.data is Some { id@ } else { retry_id@ })
            && opened.direct == s.direct
    }),
{
    repeated_opens(s, id, node, crashes);
    let cut = run(s, id, node, crashes);
    let finish = seq![true, true, true, true, true, true];
    reveal_with_fuel(completed, 7);
    assert(completed(finish) == 6);
    repeated_opens(cut, retry_id, node, finish);
    progress(run(cut, retry_id, node, finish), retry_id, node);
}

} // verus!
