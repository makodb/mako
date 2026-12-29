//! Admission and restart point for a *bound* journal. The reader has already
//! validated the header, origin, snapshot and the applied receipt (if any).
//! A data ID here can also be the encoding of a complete group of local IDs.
use vstd::prelude::*;

verus! {

#[derive(Clone, Copy)]
pub struct Journal<'a> {
    pub id: &'a [u8],
    pub sequence: u64,
    pub snapshot: bool,
    pub entries: usize,     // includes the uncommitted suffix
    pub term: u64,
    pub vote: u16,
    pub node: u16,
    pub commit: u64,
    pub first_term: u64,
    pub first_noop: bool,   // exactly the empty command tag, never a membership entry
}

#[derive(Clone, Copy)]
pub struct Disk<'a> {
    pub marker: bool,
    pub data: Option<&'a [u8]>, // None only before selector publication
    pub applied: u64,
    pub journal: Option<Journal<'a>>,
    pub direct: bool,       // founder. Other replicas publish an empty journal
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step { Create, ResumeData, CreateJournal, AppendFirst, ApplyFirst, Finish, Open, Refuse }

pub open spec fn paired(s: Disk) -> bool {
    s.data is Some && s.journal is Some && s.data.unwrap()@.len() > 0
        && s.data.unwrap()@ == s.journal.unwrap().id@
}

pub open spec fn empty(j: Journal) -> bool {
    !j.snapshot && j.sequence == 0 && j.entries == 0 && j.term == 0
        && j.vote == u16::MAX && j.commit == 0
}

pub open spec fn first(j: Journal) -> bool {
    !j.snapshot && j.sequence == 1 && j.entries == 1 && j.term == 1
        && j.node != u16::MAX && j.vote == j.node && j.commit == 1
        && j.first_term == 1 && j.first_noop
}

pub open spec fn policy(s: Disk) -> Step {
    if s.data is None {
        if s.journal is Some || s.applied != 0 { Step::Refuse }
        else if s.marker { Step::ResumeData }
        else { Step::Create }
    } else if s.journal is None {
        if s.marker && s.applied == 0 && s.data.unwrap()@.len() > 0 { Step::CreateJournal }
        else { Step::Refuse }
    } else {
        let j = s.journal.unwrap();
        if !paired(s) || s.applied > j.commit { Step::Refuse }
        else if !s.marker {
            if s.direct && j.sequence == 0 { Step::Refuse } else { Step::Open }
        } else if empty(j) {
            if s.direct { Step::AppendFirst } else { Step::Finish }
        } else if s.direct && first(j) {
            if s.applied == 0 { Step::ApplyFirst } else { Step::Finish }
        } else { Step::Refuse }
    }
}

fn same_id(a: &[u8], b: &[u8]) -> (same: bool)
    ensures same <==> a@ == b@,
{
    if a.len() != b.len() { return false; }
    let mut i = 0;
    while i < a.len()
        invariant
            i <= a.len(), a.len() == b.len(),
            forall|k: int| 0 <= k < i ==> a@[k] == b@[k],
        decreases a.len() - i,
    {
        if a[i] != b[i] { return false; }
        i += 1;
    }
    assert(a@ =~= b@);
    true
}

/// Read-only decision. Create still needs explicit permission from the caller.
/// A pending marker never authorizes replacing an existing directory.
pub fn decide(s: Disk) -> (step: Step)
    ensures
        step == policy(s),
        step == Step::Open ==> !s.marker && paired(s),
        step == Step::Create ==> s.data is None && s.journal is None && !s.marker,
        s.data is Some && !s.marker && s.journal is None ==> step == Step::Refuse,
        s.journal is Some && !empty(s.journal.unwrap()) && !first(s.journal.unwrap())
            ==> step == Step::Refuse || (!s.marker && step == Step::Open),
{
    let Some(data) = s.data else {
        if s.journal.is_some() || s.applied != 0 { return Step::Refuse; }
        return if s.marker { Step::ResumeData } else { Step::Create };
    };
    if data.is_empty() { return Step::Refuse; }
    let Some(j) = s.journal else {
        return if s.marker && s.applied == 0 { Step::CreateJournal } else { Step::Refuse };
    };
    if !same_id(data, j.id) || s.applied > j.commit { return Step::Refuse; }
    if !s.marker {
        return if s.direct && j.sequence == 0 { Step::Refuse } else { Step::Open };
    }
    if j.snapshot { return Step::Refuse; }
    if j.sequence == 0 && j.entries == 0 && j.term == 0 && j.vote == u16::MAX && j.commit == 0 {
        return if s.direct { Step::AppendFirst } else { Step::Finish };
    }
    if s.direct && j.sequence == 1 && j.entries == 1 && j.term == 1
        && j.node != u16::MAX && j.vote == j.node && j.commit == 1
        && j.first_term == 1 && j.first_noop
    {
        return if s.applied == 0 { Step::ApplyFirst } else { Step::Finish };
    }
    Step::Refuse
}

} // verus!
