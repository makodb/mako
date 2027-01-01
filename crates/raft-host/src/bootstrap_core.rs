//! Admission and restart point for a *bound* journal. The reader has already
//! validated the header, origin, snapshot and the applied receipt (if any).
//! A data ID here can also be the encoding of a complete group of local IDs.
use vstd::prelude::*;

verus! {

/// Canonical encoding covers path, schema and durability as well as the
/// original voter mapping, mode, placement and parent during creation. The
/// adapter normalizes only a lone founder's addresses. The initial voter
/// mapping remains binding until Raft commits its own configuration.
#[derive(Clone, Copy)]
pub struct Settings<'a> {
    pub group: u64,
    pub node: u16,
    pub bytes: &'a [u8],    // permanent settings, including the journal path
    pub initial: &'a [u8],  // original group setting, mode and journal tier
    pub roster: &'a [u8],   // voters and this server's addresses
}

#[derive(Clone, Copy)]
pub struct Record<'a> {
    pub id: &'a [u8],
    pub settings: Settings<'a>,
    pub direct: bool,
}

#[derive(Clone, Copy)]
pub struct Journal<'a> {
    pub group: u64,
    pub native: &'a [u8],
    pub id: &'a [u8],
    pub membership: u64,   // index of last committed membership change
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
    pub create: bool,
    pub request: Settings<'a>,
    pub record: Option<Record<'a>>,
    pub pin: Option<&'a [u8]>,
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

pub open spec fn matches_record(s: Disk, r: Record) -> bool {
    r.id@.len() > 0 && r.settings.group == s.request.group
        && r.settings.node == s.request.node && r.settings.bytes@ == s.request.bytes@
        && (!s.marker || r.settings.initial@ == s.request.initial@)
        && (!(s.marker || (s.journal is Some && s.journal.unwrap().membership == 0))
            || r.settings.roster@ == s.request.roster@)
        && (!s.marker || r.direct == s.direct)
        && (s.data is None || s.data.unwrap()@ == r.id@)
}

/// The binding survives completion. A journal fingerprint, once present,
/// cannot be substituted, even for an identical first vote and command.
pub open spec fn authorized(s: Disk) -> bool {
    s.request.group != 0 && s.request.node != u16::MAX && s.request.bytes@.len() > 0
        && s.request.initial@.len() > 0 && s.request.roster@.len() > 0
        && (if s.record is None {
            s.create && !s.marker && s.data is None && s.pin is None
        } else {
            matches_record(s, s.record.unwrap()) && (s.marker || (!s.create && s.data is Some))
        })
        && (if s.journal is None { s.pin is None } else {
            let j = s.journal.unwrap();
            j.group == s.request.group && j.node == s.request.node && j.native@.len() > 0
                && j.membership <= j.commit && (!s.marker || j.membership == 0)
                && (if s.pin is Some {
                    s.pin.unwrap()@ == j.native@ && (!s.marker || !s.direct || s.applied == 1)
                } else { s.marker })
        })
}

pub open spec fn policy(s: Disk) -> Step {
    if !authorized(s) { Step::Refuse }
    else if s.data is None {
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

fn check_record(s: Disk) -> (ok: bool)
    ensures ok <==> authorized(s),
{
    if s.request.group == 0 || s.request.node == u16::MAX || s.request.bytes.is_empty()
        || s.request.initial.is_empty() || s.request.roster.is_empty()
    {
        return false;
    }
    if let Some(r) = s.record {
        if !s.marker && s.create { return false; }
        if r.id.is_empty() || r.settings.group != s.request.group || r.settings.node != s.request.node
            || !same_id(r.settings.bytes, s.request.bytes)
            || (s.marker && !same_id(r.settings.initial, s.request.initial))
            || (s.marker && r.direct != s.direct)
        {
            return false;
        }
        let founding = match s.journal {
            Some(j) => s.marker || j.membership == 0,
            None => s.marker,
        };
        if founding && !same_id(r.settings.roster, s.request.roster) {
            return false;
        }
        if let Some(data) = s.data {
            if !same_id(data, r.id) { return false; }
        } else if !s.marker {
            return false;
        }
    } else if !s.create || s.marker || s.data.is_some() || s.pin.is_some() {
        return false;
    }
    let Some(j) = s.journal else { return s.pin.is_none(); };
    if j.group != s.request.group || j.node != s.request.node || j.native.is_empty() {
        return false;
    }
    if j.membership > j.commit || (s.marker && j.membership != 0) {
        return false;
    }
    if let Some(pin) = s.pin {
        same_id(pin, j.native) && (!s.marker || !s.direct || s.applied == 1)
    } else {
        s.marker
    }
}

/// A private tree never supplies a reader. Once the canonical name appears,
/// validation must succeed there. No fallback to a staged copy is permitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source { Prepare, Inspect, Refuse }

pub open spec fn selection(visible: bool, permitted: bool, dependent: bool) -> Source {
    if visible { Source::Inspect }
    else if permitted && !dependent { Source::Prepare }
    else { Source::Refuse }
}

fn publication(visible: bool, permitted: bool, dependent: bool) -> (source: Source)
    ensures
        source == selection(visible, permitted, dependent),
        source == Source::Inspect <==> visible,
        source == Source::Prepare <==> !visible && permitted && !dependent,
{
    if visible { return Source::Inspect; }
    if dependent || !permitted { return Source::Refuse; }
    Source::Prepare
}

pub open spec fn data_selection(selected: bool, pending: bool, recorded: bool,
                                create: bool, log: bool) -> Source {
    selection(selected, pending || (create && !recorded), log)
}

/// A surviving ADOPTING authorizes continuation without create. A sealed
/// record or a log already depends on CURRENT and prevents starting over.
pub fn data_source(selected: bool, pending: bool, recorded: bool, create: bool, log: bool)
    -> (source: Source)
    ensures
        source == data_selection(selected, pending, recorded, create, log),
        source == Source::Prepare ==> !selected && !log && (pending || (create && !recorded)),
{
    publication(selected, pending || (create && !recorded), log)
}

/// None diagnoses a schema mismatch. Only a still unbound schema at zero
/// may be filled in. Preparing a journal also requires decide's ID and pin
/// checks and the separate check of any surviving founder allocation.
pub fn journal_source(log: bool, pending: bool, applied: u64, saved: Option<&[u8]>, expected: &[u8])
    -> (result: Option<Source>)
    ensures
        result == schema_selection(log, pending, applied, saved, expected),
        result == Some(Source::Inspect) ==> log && saved is Some && saved.unwrap()@ == expected@,
        result == Some(Source::Prepare) ==> !log && pending && applied == 0,
{
    let source = publication(log, pending, applied != 0);
    match saved {
        Some(bytes) => if !same_id(bytes, expected) { return None; },
        None => if !matches!(source, Source::Prepare) { return None; },
    }
    Some(source)
}

pub open spec fn schema_selection(log: bool, pending: bool, applied: u64,
                                  saved: Option<&[u8]>, expected: &[u8]) -> Option<Source> {
    let valid = match saved {
        Some(bytes) => bytes@ == expected@,
        None => pending && !log && applied == 0,
    };
    if valid { Some(selection(log, pending, applied != 0)) } else { None }
}

pub open spec fn valid_history(applied: u64, saved: bool) -> bool {
    applied == 0 ==> !saved
}

pub fn history_allowed(applied: u64, saved: bool) -> (ok: bool)
    ensures ok <==> valid_history(applied, saved),
{
    !saved || applied != 0
}

/// Before the journal rename only the original founder may resume a
/// reservation. Afterwards the durable header fixes the group, even if
/// this caller presents a different initial roster.
pub fn allocation_owner(id: u64, header: Option<u64>, founder: bool) -> (ok: bool)
    ensures ok <==> owns_allocation(id, header, founder),
{
    match header {
        Some(group) => group == id,
        None => founder,
    }
}

pub open spec fn owns_allocation(id: u64, header: Option<u64>, founder: bool) -> bool {
    (header is Some && header.unwrap() == id) || (header is None && founder)
}

pub open spec fn reservation_matches(reserved: Option<u64>, group: u64) -> bool {
    reserved is None || reserved == Some(group)
}

/// Without a journal the creation record is the authority for the group.
/// A valid founder reservation for another creation cannot replace it.
pub fn check_reservation(reserved: Option<u64>, group: u64) -> (ok: bool)
    ensures ok <==> reservation_matches(reserved, group),
{
    match reserved {
        Some(id) => id == group,
        None => true,
    }
}

/// Read-only decision. Fresh data needs explicit permission. Once a record
/// survives, a matching restart can continue with create disabled.
pub fn decide(s: Disk) -> (step: Step)
    ensures
        step == policy(s),
        step != Step::Refuse ==> authorized(s),
        step == Step::Open ==> !s.create && !s.marker && paired(s) && s.pin is Some,
        step == Step::Create ==> s.create && s.record is None,
        step == Step::ResumeData ==> s.record is Some && s.marker,
        step == Step::Create ==> s.data is None && s.journal is None && !s.marker,
        s.data is Some && !s.marker && s.journal is None ==> step == Step::Refuse,
        s.journal is Some && !empty(s.journal.unwrap()) && !first(s.journal.unwrap())
            ==> step == Step::Refuse || (!s.marker && step == Step::Open),
{
    if !check_record(s) { return Step::Refuse; }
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
