//! Durable checkpoint publication bounds log trimming.
use vstd::prelude::*;
verus! {
// [fix, F35] (whole item) Limit per-write sync to one bound direct journal.
/// Only the founding, never-shared voter can acknowledge an ordinary
/// transaction at the OS WAL boundary. Structural entries and a voter
/// which once had peers retain the disk-before-apply rule.
pub fn defer_sync(bound: bool, unshared: bool, transaction: bool) -> (yes: bool)
    ensures yes <==> bound && unshared && transaction,
            (!bound || !unshared || !transaction) ==> !yes,
{
    bound && unshared && transaction
}

/// The journal writes its selector and range tombstone atomically. The
/// adapter supplies their actual offsets and reads the selector back after
/// the durability barrier. Only the image it names can authorize cleanup.
pub fn may_trim(requested: u64, checkpoint: u64, files_validated: bool, files_published: bool,
                selected: u64, select_op: usize, trim_op: usize) -> (allowed: bool)
    ensures allowed <==> files_validated && files_published && requested <= checkpoint
                         && selected == checkpoint && select_op < trim_op,
            allowed ==> requested <= selected,
{
    files_validated && files_published && requested <= checkpoint
        && selected == checkpoint && select_op < trim_op
}

/// The immutable image is a *past* cut. While it was being sealed both
/// application and commitment may have advanced. Neither can have gone back.
pub open spec fn covers(base: int, cut: int, applied: int, committed: int) -> bool {
    base < cut <= applied <= committed
}

pub fn publish_cut(base: u64, cut: u64, applied: u64, committed: u64,
                   same_prefix: bool) -> (ok: bool)
    ensures ok <==> same_prefix && covers(base as int, cut as int, applied as int, committed as int),
{
    same_prefix && base < cut && cut <= applied && applied <= committed
}

pub open spec fn retained(i: u64, from: u64, through: u64) -> bool {
    from <= i <= through
}

pub open spec fn position_at(base: int, offset: int) -> int {
    base + offset + 1
}

/// The log and the cumulative fingerprint deque both start at base + 1.
/// Returning a count lets the adapter drain a prefix without translating
/// an *inclusive* snapshot index into an exclusive array bound itself.
pub fn drain_count(base: u64, cut: u64, len: u64) -> (count: Option<u64>)
    ensures
        count is Some <==> base <= cut && cut - base <= len,
        count is Some ==> count->Some_0 == cut - base && count->Some_0 <= len,
        count is Some ==> forall|j: int| 0 <= j < len - count->Some_0 ==>
            position_at(base as int, count->Some_0 + j) == #[trigger] position_at(cut as int, j),
{
    if cut < base || cut - base > len { None } else { Some(cut - base) }
}

/// A working store may lag cleanup, never publication. Delete [1, cut)
/// only. The receipt at cut is both the snapshot witness and the initial
/// accumulator needed by the first retained command.
pub fn collapse(base: u64, cut: u64, head: u64, authorized: u64,
                boundary_present: bool) -> (ok: bool)
    ensures ok <==> boundary_present && 0 < cut && base <= cut <= head && cut <= authorized,
            ok ==> forall|i: u64| #[trigger] retained(i, cut, head) ==> retained(i, base, head),
{
    boundary_present && cut != 0 && base <= cut && cut <= head && cut <= authorized
}

/// The ordered iterator additionally checks each successive index and term.
pub fn valid_span(base: u64, head: u64, count: u64) -> (ok: bool)
    ensures ok <==> base <= head &&
        count == if base == 0 { head as int } else { head - base + 1 },
{
    if base == 0 { count == head } else { base <= head && count == head - base + 1 }
}

// [fix, F34] (whole item) Direct log eviction needs two independent prefixes.
/// Replay remains possible from the journal after a cache miss. Both the
/// durable log and the application must already cover the evicted command.
pub fn may_evict(index: u64, durable: u64, applied: u64) -> (ok: bool)
    ensures ok <==> 0 < index <= durable && index <= applied,
{
    index != 0 && index <= durable && index <= applied
}

// [fix, F34] (whole item) Bound the direct log by bytes and entry count.
/// Count includes in-flight reservations. Byte room is the number of slots
/// left after charging every payload. Only one outstanding command may
/// exceed the byte budget, and it still consumes one entry.
pub fn cache_fits(count: usize, slots: usize, entries: usize, outstanding: bool) -> (ok: bool)
    ensures ok <==> count <= entries && (count <= slots || (count == 1 && outstanding)),
            ok && count > slots ==> count == 1 && outstanding,
{
    count <= entries && (count <= slots || (count == 1 && outstanding))
}

/// Unknown is not evidence. The owner calls this after the durable log
/// update, for a proposal already known to have been appended. A conflicting
/// shorter suffix also replaces all later entries of the old suffix.
pub fn discarded(index: u64, term: u64, cut: u64, last: u64, saved_term: u64) -> (yes: bool)
    ensures yes <==> cut < index && (last < index || (saved_term != 0 && saved_term != term)),
{
    cut < index && (last < index || (saved_term != 0 && saved_term != term))
}

/// Do not count uncommitted entries toward a publishable cut. They still
/// count against admission, including when the old leader lost quorum.
pub fn checkpoint_due(applied_bytes: u64, threshold: u64) -> (due: bool)
    ensures due <==> threshold > 0 && applied_bytes >= threshold,
{
    threshold != 0 && applied_bytes >= threshold
}

pub fn admit(retained: u64, hard_limit: u64) -> (allowed: bool)
    ensures allowed <==> retained < hard_limit,
{
    retained < hard_limit
}

/// A peer which already compacted the requested prefix supplies its newer
/// cut. It must prove at least the entire correlated RPC, never a fraction.
pub fn covered_reply(sent_end: u64, cut: u64, same_prefix: bool) -> (allowed: bool)
    ensures allowed <==> same_prefix && sent_end <= cut,
{
    same_prefix && sent_end <= cut
}

// [fix, F36] (whole item) Share the checkpoint recovery decision across drivers.
/// Replay (after, through] from the selected image or the working state.
/// At equality the application still has to compare the two states.
#[derive(Clone, Copy)]
pub struct ReplayPlan {
    pub restore: bool,
    pub after: u64,
    pub through: u64,
}

pub open spec fn reopen(
    cut: (u64, u64), named: bool, image: Option<(u64, u64)>, applied: u64, commit: u64,
) -> Option<ReplayPlan> {
    if cut.0 <= commit && applied <= commit
        && (if named { image == Some(cut) } else { image is None && cut == (0, 0) }) {
        Some(ReplayPlan {
            restore: named && applied <= cut.0,
            after: if applied > cut.0 { applied } else { cut.0 },
            through: commit,
        })
    } else { None }
}

// [fix, F36] (whole item) Check the chosen image and replay bounds together.
/// The journal supplies the selected (index, term) and whether it names
/// a reference. The host supplies only the image read under that lease.
/// Ignore newer directories and synced but unselected references.
pub fn checkpoint_replay(
    cut: (u64, u64), named: bool, image: Option<(u64, u64)>, applied: u64, commit: u64,
) -> (plan: Option<ReplayPlan>)
    ensures plan == reopen(cut, named, image, applied, commit),
{
    if applied > commit || cut.0 > commit {
        return None;
    }
    let restore = match image {
        Some((index, term)) => {
            if !named || index != cut.0 || term != cut.1 {
                return None;
            }
            applied <= index
        },
        None => {
            if named || cut.0 != 0 || cut.1 != 0 {
                return None;
            }
            false
        },
    };
    Some(ReplayPlan { restore, after: if restore { cut.0 } else { applied }, through: commit })
}

// Fold the ordered suffix [start, end) into the complete application state
// (including active votes, session high-water mark, tokens and results), or
// into a cumulative digest. No property of the transition or hash is assumed.
pub open spec fn replay<S, E>(seed: S, log: Seq<E>, start: int, end: int,
                              step: spec_fn(S, E) -> S) -> S
    recommends 0 <= start <= end <= log.len(),
    decreases end - start,
{
    if end <= start { seed }
    else { step(replay(seed, log, start, end - 1, step), log[end - 1]) }
}

/// Handoff reads a cold prefix from the journal followed by the newest
/// entries of this owner in FIFO order. Any split, including an empty
/// cache, must reproduce every term and command and every replay endpoint.
pub proof fn replay_cached_suffix<S, E>(
    seed: S, log: Seq<E>, split: int, cached: Seq<E>, end: int, step: spec_fn(S, E) -> S,
)
    requires
        0 <= split <= log.len(), cached.len() == log.len() - split,
        forall|j: int| 0 <= j < cached.len() ==> #[trigger] cached[j] == log[split + j],
        0 <= end <= log.len(),
    ensures ({
        let restored = log.take(split) + cached;
        restored == log && replay(seed, restored, 0, end, step) == replay(seed, log, 0, end, step)
    }),
{
    let restored = log.take(split) + cached;
    assert forall|i: int| 0 <= i < log.len() implies #[trigger] restored[i] == log[i] by {
        if i < split {
            assert(log.take(split)[i] == log[i]);
        } else {
            assert(cached[i - split] == log[i]);
        }
    }
    assert(restored =~= log);
}

/// For every possible later snapshot or restart boundary, the cut plus
/// suffix yields exactly the same state and thus the same answer to *any*
/// retry/query. In particular a retained suffix may already contain writes
/// that committed concurrently with checkpoint publication.
pub proof fn preserves_recovery<S, E, Answer>(
    prior: S, log: Seq<E>, base: int, cut: int, applied: int, committed: int,
    end: int, step: spec_fn(S, E) -> S, ask: spec_fn(S) -> Answer,
)
    requires 0 <= base, covers(base, cut, applied, committed),
             committed <= log.len(), cut <= end <= committed,
    ensures
        replay(replay(prior, log, base, cut, step), log, cut, end, step)
            == replay(prior, log, base, end, step),
        ask(replay(replay(prior, log, base, cut, step), log, cut, end, step))
            == ask(replay(prior, log, base, end, step)),
    decreases end - cut,
{
    if cut < end {
        preserves_recovery(prior, log, base, cut, applied, committed, end - 1, step, ask);
    }
}

/// At rotation each file may end at a different complete batch. Forcing
/// the previous WAL before writing the next one makes their concatenation
/// a single prefix, even if the first batch of the new WAL tears.
pub proof fn wal_rotation<E>(old: Seq<E>, new: Seq<E>, old_cut: int, new_cut: int)
    requires
        0 <= old_cut <= old.len(), 0 <= new_cut <= new.len(),
        new.len() > 0 ==> old_cut == old.len(),
    ensures
        old.take(old_cut) + new.take(new_cut) == (old + new).take(old_cut + new_cut),
{
    let recovered = old.take(old_cut) + new.take(new_cut);
    assert forall|i: int| 0 <= i < recovered.len() implies
        #[trigger] recovered[i] == (old + new)[i] by {
        if i < old_cut {
            assert(old.take(old_cut)[i] == old[i]);
        } else {
            assert(new.take(new_cut)[i - old_cut] == new[i - old_cut]);
        }
    }
    assert(recovered =~= (old + new).take(old_cut + new_cut));
}

/// Positions are relative to the last selected checkpoint (zero also
/// models the founding seed). Every atomic row flush forces through its
/// receipt. A process stop preserves all written batches. A machine stop
/// can lose only a suffix after the last barrier. The input log here is
/// the surviving complete WAL prefix, excluding any incomplete last batch.
pub proof fn local_recovery<S, E, Answer>(
    seed: S, log: Seq<E>, rows: int, forced: int, written: int,
    acknowledged: int, sync: bool, process_stop: bool,
    step: spec_fn(S, E) -> S, ask: spec_fn(S) -> Answer,
)
    requires
        0 <= rows <= forced <= log.len() <= written,
        0 <= acknowledged <= written,
        sync ==> acknowledged <= forced,
        process_stop ==> log.len() == written,
    ensures
        rows <= log.len(),
        (sync || process_stop) ==> acknowledged <= log.len(),
        replay(replay(seed, log, 0, rows, step), log, rows, log.len() as int, step)
            == replay(seed, log, 0, log.len() as int, step),
        ask(replay(replay(seed, log, 0, rows, step), log, rows, log.len() as int, step))
            == ask(replay(seed, log, 0, log.len() as int, step)),
{
    if rows > 0 {
        preserves_recovery(seed, log, 0, rows, forced, log.len() as int, log.len() as int, step, ask);
    }
}

/// The application replays a physically shortened sequence, starting at
/// its offset zero. Its old, absolute position still names the same entry.
proof fn suffix_replay<S, E>(
    seed: S, log: Seq<E>, cut: int, end: int, step: spec_fn(S, E) -> S,
)
    requires 0 <= cut <= end <= log.len(),
    ensures replay(seed, log.skip(cut), 0, end - cut, step)
        == replay(seed, log, cut, end, step),
    decreases end - cut,
{
    if cut < end {
        suffix_replay(seed, log, cut, end - 1, step);
        assert(log.skip(cut)[end - cut - 1] == log[end - 1]);
    }
}

/// Crash before atomic publication selects (prior, log). After publication
/// restart and snapshot send use (image, log.skip(count)), even if receipt
/// pruning has not run. Replaying any committed endpoint gives the same
/// retry answer. The remaining uncommitted tail must also be unchanged.
pub proof fn checkpoint_preserves<S, E, Answer>(
    prior: S, log: Seq<E>, base: int, cut: int, applied: int, committed: int,
    count: int, end: int, step: spec_fn(S, E) -> S, ask: spec_fn(S) -> Answer,
)
    requires
        0 <= base, covers(base, cut, applied, committed),
        count == cut - base, committed - base <= log.len(),
        cut <= end <= committed,
    ensures ({
        let image = replay(prior, log, 0, count, step);
        let new = replay(image, log.skip(count), 0, end - cut, step);
        let old = replay(prior, log, 0, end - base, step);
        new == old && ask(new) == ask(old) &&
        log.skip(count).len() == log.len() - count &&
        forall|i: int| cut < i <= base + log.len() ==>
            #[trigger] log.skip(count)[i - cut - 1] == log[i - base - 1]
    }),
{
    let image = replay(prior, log, 0, count, step);
    suffix_replay(image, log, count, end - base, step);
    preserves_recovery(prior, log, 0, count, applied - base, committed - base, end - base, step, ask);
}

/// The working state can be *ahead* of the selected cut. Its first missing
/// entry need not be the first entry in the shortened journal.
proof fn replay_retained<S, E>(
    seed: S, log: Seq<E>, cut: int, after: int, through: int, step: spec_fn(S, E) -> S,
)
    requires 0 <= cut <= after <= through <= log.len(),
    ensures replay(replay(seed, log, 0, after, step), log.skip(cut), after - cut, through - cut, step)
        == replay(seed, log, 0, through, step),
    decreases through - after,
{
    if after < through {
        replay_retained(seed, log, cut, after, through - 1, step);
        assert(log.skip(cut)[through - cut - 1] == log[through - 1]);
    }
}

/// Every crash prefix of a checkpoint publication, including the first
/// (old = (0, 0)). commits[i] is the journal commit after i durable writes.
/// Unrelated writes may intervene, and pruning and GC may finish in either
/// order. Assign steps that never complete ordinals beyond the crash.
///
/// Disk assumptions
/// * The frozen generation and its reference survive their file and directory
///   barriers. Only the journal's atomic selector + prefix deletion switches
///   authority. An interrupted batch can land on either side. Receipt pruning
///   and retirement of the old generation wait for the confirmed switch.
/// * Under the exclusive lease, decoding, origin and receipt checks bind each
///   usable image and working state to the indicated prefix of the same log.
///   Failed reads, authentication or installation abort open. Successful
///   application of an entry implements step. The tail may be uncommitted.
/// * Commits never regress. A protected reply has an earlier journal write
///   covering it (ack_at). Process death preserves all written batches.
///   Power loss preserves only forced replies. See local_recovery for the
///   weaker guarantee on unforced local transactions.
///
/// Either image may be missing or mismatched. Only the selected one matters.
/// An accepted plan reconstructs exactly the untrimmed committed history,
/// including concurrent commits and every earlier protected reply.
pub proof fn checkpoint_crash_prefix<S, E>(
    seed: S, log: Seq<E>, step: spec_fn(S, E) -> S,
    old: (u64, u64), next: (u64, u64),
    old_image: Option<(u64, u64)>, next_image: Option<(u64, u64)>,
    files: nat, reference: nat, switch: nat, prune: nat, retire: nat, prefix: nat,
    applied: u64, commits: Seq<u64>, ack_at: nat, acknowledged: u64,
)
    requires
        prefix < commits.len(), commits[prefix as int] <= log.len(),
        forall|i: int, j: int| 0 <= i <= j < commits.len() ==>
            #[trigger] commits[i] <= #[trigger] commits[j],
        ack_at <= prefix, acknowledged <= commits[ack_at as int],
        old.0 == 0 ==> old.1 == 0,
        old.0 < next.0, old.0 <= commits[0],
        switch <= prefix ==> next.0 <= commits[switch as int],
        files < reference < switch, switch < prune, switch < retire,
    ensures ({
        let commit = commits[prefix as int];
        let published = switch <= prefix;
        let selected = if published { next } else { old };
        let image = if published { next_image } else { old_image };
        let retained = if published { log.skip(next.0 as int) } else { log.skip(old.0 as int) };
        let receipt_floor = if prune <= prefix { next.0 } else { old.0 };
        let plan = reopen(selected, selected.0 != 0, image, applied, commit);
        let expected = if selected.0 == 0 { None } else { Some(selected) };
        (published ==> files <= prefix && reference <= prefix)
        && (!published ==> prefix < retire)
        && receipt_floor <= selected.0 <= commit
        && acknowledged <= commit
        && (plan is Some <==> image == expected && applied <= commit)
        && (plan is Some ==> {
            let p = plan.unwrap();
            let start = if p.restore { image.unwrap().0 } else { applied };
            let state = replay(seed, log, 0, start as int, step);
            let suffix = retained.subrange(p.after - selected.0, p.through - selected.0);
            let recovered = log.take(start as int) + suffix;
            (p.restore <==> selected.0 != 0 && applied <= selected.0)
            && (p.restore ==> image == Some(selected))
            && selected.0 <= start == p.after <= p.through == commit
            && recovered == log.take(commit as int)
            && recovered.take(acknowledged as int) == log.take(acknowledged as int)
            && replay(state, retained, p.after - selected.0, p.through - selected.0, step)
                == replay(seed, log, 0, commit as int, step)
        })
    }),
{
    let commit = commits[prefix as int];
    let selected = if switch <= prefix { next } else { old };
    let image = if switch <= prefix { next_image } else { old_image };
    assert(acknowledged <= commit);
    assert(selected.0 <= commit);
    if let Some(p) = reopen(selected, selected.0 != 0, image, applied, commit) {
        let cut = selected.0 as int;
        let start = p.after as int;
        let end = p.through as int;
        let suffix = log.skip(cut).subrange(start - cut, end - cut);
        assert(suffix =~= log.subrange(start, end));
        assert(log.take(start) + suffix =~= log.take(end));
        assert(log.take(end).take(acknowledged as int) =~= log.take(acknowledged as int));
        replay_retained(seed, log, cut, start, end, step);
    }
}

}
