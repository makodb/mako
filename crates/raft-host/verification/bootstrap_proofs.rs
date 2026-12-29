//! A crash can preserve the old state or the result of a publication. Only
//! the first durable intent chooses data and group IDs. The journal's native
//! ID is independently chosen at journal publication. The final operation
//! pins it first, then retires the marker. The intermediate state is also
//! covered below. Adapters supply an exclusive lease and canonical settings.
use super::bootstrap_core::*;
use vstd::prelude::*;

verus! {

#[derive(Clone, Copy)]
pub struct Draw<'a> {
    pub id: &'a [u8],
    pub group: u64,
    pub native: &'a [u8],
}

pub open spec fn valid(d: Draw) -> bool {
    d.id@.len() > 0 && d.group != 0 && d.native@.len() > 0
}

pub open spec fn fresh(s: Disk) -> bool {
    !s.marker && s.data is None && s.journal is None && s.applied == 0
        && s.create && s.record is None && s.pin is None && s.request.group != 0
        && s.request.node != u16::MAX && s.request.bytes@.len() > 0
        && s.request.initial@.len() > 0 && s.request.roster@.len() > 0
}

/// Observable crash invariant, independent of the choice of action.
pub open spec fn creating(s: Disk) -> bool {
    authorized(s) && (if s.journal is None {
        s.applied == 0 && (s.data is None || (s.marker && s.data.unwrap()@.len() > 0))
    } else {
        let j = s.journal.unwrap();
        paired(s) && j.node != u16::MAX && (
            (empty(j) && s.applied == 0 && (s.marker || !s.direct))
            || (s.direct && first(j) && (s.applied == 1 || (s.marker && s.applied == 0)))
        )
    })
}

/// The caller resolves the group from the durable record once it exists.
/// The encoded settings include the caller's original group setting.
pub open spec fn publish<'a>(s: Disk<'a>, d: Draw<'a>) -> Disk<'a> {
    match policy(s) {
        Step::Create => {
            let settings = Settings { group: d.group, ..s.request };
            Disk { marker: true, create: false, request: settings,
                record: Some(Record { id: d.id, settings, direct: s.direct }), ..s }
        },
        Step::ResumeData => Disk { data: Some(s.record.unwrap().id), ..s },
        Step::CreateJournal => Disk { journal: Some(Journal {
            id: s.data.unwrap(), group: s.record.unwrap().settings.group, native: d.native,
            membership: 0, sequence: 0, snapshot: false, entries: 0, term: 0, vote: u16::MAX,
            node: s.record.unwrap().settings.node, commit: 0, first_term: 0, first_noop: false,
        }), ..s },
        Step::AppendFirst => Disk { journal: Some(Journal {
            sequence: 1, entries: 1, term: 1, vote: s.journal.unwrap().node,
            commit: 1, first_term: 1, first_noop: true, ..s.journal.unwrap()
        }), ..s },
        Step::ApplyFirst => Disk { applied: 1, ..s },
        Step::Finish => Disk { marker: false, pin: Some(s.journal.unwrap().native), create: false, ..s },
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
pub proof fn safety(s: Disk, d: Draw)
    ensures
        policy(s) == Step::Open ==> !s.create && !s.marker && paired(s) && s.pin is Some,
        s.data is Some && !s.marker ==> policy(s) == Step::Open || policy(s) == Step::Refuse,
        s.data is Some && !s.marker && s.journal is None ==> policy(s) == Step::Refuse,
        policy(s) == Step::Create ==> fresh(s),
        policy(s) == Step::ResumeData ==> s.marker && s.record is Some && s.data is None
            && publish(s, d).data == Some(s.record.unwrap().id),
        policy(s) == Step::CreateJournal ==> s.marker && s.data is Some
            && s.applied == 0 && s.journal is None && s.record is Some
            && publish(s, d).journal.unwrap().group == s.record.unwrap().settings.group
            && publish(s, d).journal.unwrap().node == s.record.unwrap().settings.node,
        policy(s) == Step::AppendFirst ==> paired(s) && s.marker && s.direct
            && s.applied == 0 && empty(s.journal.unwrap()),
        policy(s) == Step::ApplyFirst ==> paired(s) && s.marker && s.direct
            && s.applied == 0 && first(s.journal.unwrap()),
        policy(s) == Step::Finish ==> s.marker && paired(s)
            && (if s.direct { first(s.journal.unwrap()) && s.applied == 1 }
                else { empty(s.journal.unwrap()) && s.applied == 0 }),
        s.record is Some ==> publish(s, d).record == s.record,
        s.pin is Some ==> publish(s, d).pin == s.pin,
        s.data is Some ==> publish(s, d).data == s.data,
        s.journal is Some ==> publish(s, d).journal.unwrap().id == s.journal.unwrap().id,
        s.journal is Some && !empty(s.journal.unwrap())
            ==> publish(s, d).journal == s.journal,
        s.marker && s.journal is Some && !empty(s.journal.unwrap())
            && !(s.direct && first(s.journal.unwrap())) ==> policy(s) == Step::Refuse,
{}

pub proof fn wrong_record(s: Disk, r: Record)
    requires s.record == Some(r),
    ensures
        r.settings.group != s.request.group ==> policy(s) == Step::Refuse,
        r.settings.node != s.request.node ==> policy(s) == Step::Refuse,
        r.settings.bytes@ != s.request.bytes@ ==> policy(s) == Step::Refuse,
        s.marker && r.settings.initial@ != s.request.initial@ ==> policy(s) == Step::Refuse,
        (s.marker || (s.journal is Some && s.journal.unwrap().membership == 0))
            && r.settings.roster@ != s.request.roster@ ==> policy(s) == Step::Refuse,
        s.marker && r.direct != s.direct ==> policy(s) == Step::Refuse,
        s.data is Some && s.data.unwrap()@ != r.id@ ==> policy(s) == Step::Refuse,
        s.journal is Some && (s.journal.unwrap().group != r.settings.group
            || s.journal.unwrap().node != r.settings.node) ==> policy(s) == Step::Refuse,
        s.pin is Some && (s.journal is None || s.pin.unwrap()@ != s.journal.unwrap().native@)
            ==> policy(s) == Step::Refuse,
        !s.marker && s.pin is None ==> policy(s) == Step::Refuse,
{}

/// An opener claiming an empty path can lose the race before the lease is
/// taken. Even a completed learner with sequence zero belongs to the winner.
pub proof fn lost_creation_race(s: Disk, d: Draw)
    requires s.create, !s.marker, s.data is Some || s.record is Some || s.journal is Some,
    ensures policy(s) == Step::Refuse, publish(s, d) == s,
{}

/// The initial placement/label is mutable after sealing. The voter list
/// has its own transition, when the journal first commits a configuration.
pub proof fn finished_settings<'a>(s: Disk<'a>, initial: &'a [u8])
    requires policy(s) == Step::Open, initial@.len() > 0,
    ensures policy(Disk {
        request: Settings { initial, ..s.request }, ..s
    }) == Step::Open,
{}

pub proof fn committed_roster<'a>(s: Disk<'a>, roster: &'a [u8])
    requires policy(s) == Step::Open, s.journal.unwrap().membership > 0, roster@.len() > 0,
    ensures policy(Disk {
        request: Settings { roster, ..s.request }, ..s
    }) == Step::Open,
{}

pub proof fn progress(s: Disk, d: Draw)
    requires creating(s), valid(d),
    ensures
        policy(s) != Step::Refuse,
        creating(publish(s, d)),
        policy(s) != Step::Open ==> remaining(publish(s, d)) < remaining(s),
        policy(s) == Step::Open ==> !s.marker && paired(s) && s.pin is Some
            && (if s.direct { first(s.journal.unwrap()) && s.applied == 1 }
                else { empty(s.journal.unwrap()) && s.applied == 0 }),
{}

/// A stop between the pin and the completion rename remains admissible and
/// needs exactly the same final operation. No new allocation is possible.
pub proof fn interrupted_finish(s: Disk, d: Draw)
    requires policy(s) == Step::Finish,
    ensures ({
        let pinned = Disk { pin: Some(s.journal.unwrap().native), ..s };
        creating(pinned) && policy(pinned) == Step::Finish
            && publish(pinned, d) == publish(s, d)
            && policy(publish(pinned, d)) == Step::Open
    }),
{}

/// Each bit says whether the attempted operation survived the stop.
pub open spec fn run<'a>(s: Disk<'a>, d: Draw<'a>, attempts: Seq<bool>) -> Disk<'a>
    decreases attempts.len(),
{
    if attempts.len() == 0 { s }
    else {
        let next = if attempts[0] { publish(s, d) } else { s };
        run(next, d, attempts.drop_first())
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
pub proof fn stable_admission(s: Disk, d: Draw, attempts: Seq<bool>)
    requires (!s.marker && s.data is Some) || policy(s) == Step::Refuse,
    ensures
        policy(s) == Step::Open || policy(s) == Step::Refuse,
        !paired(s) ==> policy(s) == Step::Refuse,
        run(s, d, attempts) == s,
    decreases attempts.len(),
{
    safety(s, d);
    if attempts.len() != 0 {
        stable_admission(s, d, attempts.drop_first());
    }
}

pub open spec fn chosen_id<'a>(s: Disk<'a>, d: Draw<'a>) -> &'a [u8] {
    if s.record is Some { s.record.unwrap().id } else { d.id }
}

pub open spec fn chosen_group(s: Disk, d: Draw) -> u64 {
    if s.record is Some { s.record.unwrap().settings.group } else { d.group }
}

/// No fairness assumption about crashes. Every finite prefix is restartable.
/// Six surviving operations suffice regardless of how many attempts were lost.
pub proof fn repeated_opens(s: Disk, d: Draw, attempts: Seq<bool>)
    requires creating(s), valid(d),
    ensures
        creating(run(s, d, attempts)),
        run(s, d, attempts).direct == s.direct,
        run(s, d, attempts).request.node == s.request.node,
        run(s, d, attempts).request.bytes == s.request.bytes,
        run(s, d, attempts).request.initial == s.request.initial,
        run(s, d, attempts).request.roster == s.request.roster,
        s.record is Some ==> run(s, d, attempts).record == s.record,
        chosen_id(run(s, d, attempts), d) == chosen_id(s, d),
        chosen_group(run(s, d, attempts), d) == chosen_group(s, d),
        run(s, d, attempts).data == s.data ||
            (s.data is None && run(s, d, attempts).data == Some(chosen_id(s, d))),
        policy(run(s, d, attempts)) != Step::Refuse,
        completed(attempts) >= remaining(s) ==> policy(run(s, d, attempts)) == Step::Open,
    decreases attempts.len(),
{
    progress(s, d);
    if attempts.len() != 0 {
        let next = if attempts[0] { publish(s, d) } else { s };
        repeated_opens(next, d, attempts.drop_first());
    }
}

/// Even on an arbitrary (possibly corrupt) input, a restart can never
/// replace an existing authority or change a nonempty journal.
pub proof fn preserve_journal(s: Disk, d: Draw, attempts: Seq<bool>)
    requires s.journal is Some,
    ensures ({
        let old = s.journal.unwrap();
        let new = run(s, d, attempts).journal;
        new is Some && new.unwrap().id == old.id && new.unwrap().node == old.node
            && new.unwrap().native == old.native && new.unwrap().group == old.group
            && (!empty(old) ==> new == s.journal)
    }),
    decreases attempts.len(),
{
    safety(s, d);
    if attempts.len() != 0 {
        let next = if attempts[0] { publish(s, d) } else { s };
        preserve_journal(next, d, attempts.drop_first());
    }
}

/// Only an unpublished ID can be chosen again after power loss. Once the
/// intent survives, even a different draw must preserve both recorded IDs.
pub proof fn restart_from_any_cut(s: Disk, d: Draw, retry: Draw, crashes: Seq<bool>)
    requires fresh(s), valid(d), valid(retry),
    ensures ({
        let cut = run(s, d, crashes);
        let opened = run(cut, retry, seq![true, true, true, true, true, true]);
        policy(opened) == Step::Open && !opened.marker && paired(opened)
            && opened.data.unwrap()@ == (if cut.record is Some { d.id@ } else { retry.id@ })
            && opened.journal.unwrap().group == (if cut.record is Some { d.group } else { retry.group })
            && opened.request.node == s.request.node && opened.request.bytes == s.request.bytes
            && opened.request.initial == s.request.initial
            && opened.request.roster == s.request.roster
            && opened.pin.unwrap()@ == opened.journal.unwrap().native@
            && opened.direct == s.direct
    }),
{
    repeated_opens(s, d, crashes);
    let cut = run(s, d, crashes);
    let finish = seq![true, true, true, true, true, true];
    reveal_with_fuel(completed, 7);
    assert(completed(finish) == 6);
    repeated_opens(cut, retry, finish);
    progress(run(cut, retry, finish), retry);
}

} // verus!
