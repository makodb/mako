//! Refine publication of a standalone history-enabled store to the logical
//! creation steps. No table contents or temporary path can serve as a name.
use super::bootstrap_core::*;
use super::bootstrap_proofs::*;
use super::creation_core::{clean_history, record_name, RecordName};
use vstd::prelude::*;

verus! {

/// The batch may already be recoverable inside the private tree. Neither a
/// stray temp file nor the public convenience link changes the selected name.
pub open spec fn visible<T>(k: nat, batch: nat, rename: nat, value: T) -> Option<T> {
    let private = if k >= batch { Some(value) } else { None };
    if k >= rename { private } else { None }
}

/// One rule for the ownership batch selected by CURRENT and the flushed
/// journal header selected by the directory rename. It holds for arbitrary
/// staging lengths, including a complete but unselected private tree.
pub proof fn publication_prefix<T>(k: nat, batch: nat, rename: nat, value: T,
                                   permit: bool, dependent: bool)
    requires batch < rename,
    ensures ({
        let name = visible(k, batch, rename, value);
        let plan = selection(name is Some, permit, dependent);
        (k >= rename ==> name == Some(value) && plan == Source::Inspect)
        && (k < rename ==> name is None &&
            plan == (if permit && !dependent { Source::Prepare } else { Source::Refuse }))
    }),
{}

/// The observations in addition to the decoded logical Disk. The schema is
/// bound after CURRENT, the reservation before the journal directory rename.
#[derive(Clone, Copy)]
pub struct Evidence<'a> {
    pub disk: Disk<'a>,
    pub schema: Option<&'a [u8]>,
    pub history: bool,
    pub private_index: u64,
    pub founder: bool,
    pub allocation: Option<u64>,
}

/// Model the guards in log_ownership::inspect before the existing plan_data,
/// require_new_journal or plan_open decision. A present allocation has passed
/// the checksum and setting checks, but must still belong to this creation.
pub open spec fn admission(e: Evidence, expected: &[u8]) -> Step {
    let s = e.disk;
    let selected = data_selection(s.data is Some, s.marker, s.record is Some, s.create,
                                  s.journal is Some);
    if selected == Source::Refuse { Step::Refuse }
    else if selected == Source::Prepare {
        if e.allocation is Some || !clean_history(e.history, e.private_index) {
            Step::Refuse
        } else { policy(s) }
    } else {
        let source = schema_selection(s.journal is Some, s.marker, s.applied, e.schema, expected);
        let group = match s.journal { Some(j) => Some(j.group), None => None };
        if !valid_history(s.applied, e.history) || source is None || source == Some(Source::Refuse)
            || (e.allocation is Some && !owns_allocation(e.allocation.unwrap(), group, e.founder))
            || (s.journal is None && !reservation_matches(e.allocation, s.request.group))
        { Step::Refuse } else { policy(s) }
    }
}

/// Even observations that do not form a legal prefix must not select a
/// mismatched pair, skip the schema barrier, or replace a surviving journal.
pub proof fn no_mixed_publication(e: Evidence, expected: &[u8])
    ensures ({
        let s = e.disk;
        let step = admission(e, expected);
        step != Step::Refuse ==> (
            step == policy(s)
            && (s.journal is Some ==> paired(s) && e.schema is Some
                && e.schema.unwrap()@ == expected@ && s.journal.unwrap().group == s.request.group)
            && (s.data is None ==> !e.history && e.private_index == 0 && s.journal is None)
            && (s.data is Some ==> s.record is Some && s.record.unwrap().id@ == s.data.unwrap()@
                && (s.applied == 0 ==> !e.history))
            && (e.allocation is Some ==> s.data is Some && e.allocation.unwrap() == s.request.group
                && (s.journal is None ==> e.founder))
            && (s.data is Some && e.schema is Some ==> e.schema.unwrap()@ == expected@)
            && (s.data is Some && e.schema is None ==> s.marker && s.applied == 0 && s.journal is None)
            && (step == Step::CreateJournal ==> s.marker && s.applied == 0 && s.pin is None
                && s.journal is None)
            && (step == Step::Open ==> !s.marker && paired(s) && s.pin is Some
                && s.pin.unwrap()@ == s.journal.unwrap().native@)
        )
    }),
{}

pub open spec fn staged_header<'a>(s: Disk<'a>, d: Draw<'a>) -> Journal<'a> {
    Journal {
        group: d.group, id: d.id, native: d.native, node: s.request.node,
        membership: 0, sequence: 0, entries: 0, snapshot: false, term: 0,
        vote: u16::MAX, commit: 0, first_term: 0, first_noop: false,
    }
}

// Ordinals of durable effects in CONTROLLER_CUTS, GENERATION_CUTS,
// SELECTOR_CUTS, ALLOCATION_CUTS and JOURNAL_CUTS (one-based). A crash
// during an atomic operation projects to the prefix before or after it.
// Intermediate file writes and repeated syncs do not advance authority.
pub open spec fn prefix<'a>(s: Disk<'a>, d: Draw<'a>, schema: &'a [u8], k: nat,
                             create: bool) -> Evidence<'a> {
    let marked = record_name(k >= 8, None) == RecordName::Adopting; // ADOPTING rename
    let request = if marked { Settings { group: d.group, ..s.request } } else { s.request };
    let record = if marked { Some(Record { id: d.id, settings: request, direct: s.direct }) }
                 else { None };
    let data = visible(k, 17, 22, d.id); // ownership batch, CURRENT rename
    let bound = if k >= 28 { Some(schema) } else { None };
    let allocation = if 33 <= k < 48 { Some(d.group) } else { None };
    let header = staged_header(s, d);
    let journal = visible(k, 38, 45, header); // header batch, log rename
    Evidence {
        disk: Disk { create: create && data is None, request, record, marker: marked, data, journal, ..s },
        schema: bound, history: false, private_index: 0, founder: true, allocation,
    }
}

/// Rebuilding a private stage may choose a different native ID. Once a
/// journal is selected even an arbitrarily long retry cannot change it.
pub proof fn native_at_publication(s: Disk, d: Draw, attempts: Seq<bool>)
    ensures ({
        let after = run(s, d, attempts);
        after.journal is Some ==> after.journal.unwrap().native ==
            (if s.journal is Some { s.journal.unwrap().native } else { d.native })
    }),
    decreases attempts.len(),
{
    if attempts.len() != 0 {
        let next = if attempts[0] { publish(s, d) } else { s };
        native_at_publication(next, d, attempts.drop_first());
    }
}

/// Disk assumptions: exclusive leases, stable data/group IDs and settings,
/// atomic ordered RocksDB batches and rename, truthful flushes and directory
/// barriers. Strict readers either return the exact bytes of a complete
/// record or refuse. A visible rename may survive before its parent sync.
/// Private initialization is repeatable. No history command, receipt or
/// user acknowledgement precedes the first entry. The opener completes
/// schema binding before creating a journal, and removes an allocation only
/// after publication. These are the local direct creation cuts through
/// allocation removal. Each retry either leaves the durable state unchanged
/// or publishes one logical effect. Re-entering after any finite sequence
/// preserves the authorities. Ordinary writes use normal recovery.
pub proof fn bootstrap_crash_prefix(s: Disk, d: Draw, retry: Draw, schema: &[u8],
                                   k: nat, create: bool, attempts: Seq<bool>)
    requires fresh(s), s.direct, valid(d), valid(retry),
    ensures ({
        let e = prefix(s, d, schema, k, create);
        let step = admission(e, schema);
        let opened = run(e.disk, retry, attempts);
        step == (if k < 8 { if create { Step::Create } else { Step::Refuse } }
                 else if k < 22 { Step::ResumeData }
                 else if k < 45 { Step::CreateJournal }
                 else { Step::AppendFirst })
        && (e.disk.record is Some <==> k >= 8)
        && (e.disk.data is Some <==> k >= 22)
        && (e.schema is Some <==> k >= 28)
        && (e.allocation is Some <==> 33 <= k < 48)
        && (e.disk.journal is Some <==> k >= 45)
        && (step == Step::Refuse ==> opened == e.disk)
        && (step != Step::Refuse ==> (
            creating(opened) && policy(opened) != Step::Refuse
            && (completed(attempts) >= remaining(e.disk) ==> policy(opened) == Step::Open)
            && chosen_id(opened, retry)@ == (if k < 8 { retry.id@ } else { d.id@ })
            && chosen_group(opened, retry) == (if k < 8 { retry.group } else { d.group })
            && (opened.data is Some ==> opened.data.unwrap()@ == chosen_id(opened, retry)@)
            && (opened.journal is Some ==> paired(opened)
                && opened.journal.unwrap().group == chosen_group(opened, retry)
                && opened.journal.unwrap().native@ == (if k < 45 { retry.native@ } else { d.native@ }))
            && (policy(opened) == Step::Open ==> (
                !opened.marker && paired(opened) && first(opened.journal.unwrap()) && opened.applied == 1
                && opened.pin is Some && opened.pin.unwrap()@ == opened.journal.unwrap().native@
                && admission(Evidence { disk: opened, schema: Some(schema), allocation: None, ..e },
                             schema) == Step::Open
            ))
            && opened.request.bytes == s.request.bytes && opened.request.node == s.request.node
            && opened.request.initial == s.request.initial && opened.request.roster == s.request.roster
        ))
    }),
{
    let e = prefix(s, d, schema, k, create);
    let cut = e.disk;
    publication_prefix(k, 17, 22, d.id, cut.marker || create, cut.journal is Some);
    publication_prefix(k, 38, 45, staged_header(s, d), cut.marker, cut.applied != 0);
    no_mixed_publication(e, schema);
    if k < 8 && !create {
        stable_admission(cut, retry, attempts);
    } else {
        assert(creating(cut));
        repeated_opens(cut, retry, attempts);
        progress(run(cut, retry, attempts), retry);
        native_at_publication(cut, retry, attempts);
    }
}

} // verus!
