//! One authenticated accumulator at the snapshot. Raft also needs each
//! retained position. A direct writer only needs the head and a frozen cut.
//! Both writers extend it from the *journal's* exact tagged bytes. Application
//! receipts never seed the journal side of an ownership comparison.
use crate::{OrderedEntry, Position};
use raft_store::{journal::View, SavedState};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const DEFAULT_CHECKPOINT_BYTES: u64 = 256 << 20;
pub const DEFAULT_LOCAL_CHECKPOINT_BYTES: u64 = 2 << 30;

// The authenticated seal always carries the group's setting, including
// the original 256 MiB when no command has selected another value. A
// direct-only default must never become a replicated setting. Bind its
// descriptor to this exact cut. An older writer can select another cut
// without knowing about this descriptor, including after setting 256 MiB.
fn policy_key(group: u64, cut: u64) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::new().chain_update(b"raft-host:direct-checkpoint-default:v1")
        .chain_update(group.to_be_bytes()).chain_update(cut.to_be_bytes()).finalize().into()
}
// e + index (9), term (8), command tag (1). The setting carries a u64.
pub(crate) const ENTRY_BYTES: u64 = 18;
pub(crate) const SETTING_BYTES: u64 = ENTRY_BYTES + 8;
// Reserve for optional singleton readdresses. An election can never depend
// on this space: it may be the only way to make a suffix committable.
const CONTROL_RESERVE: u64 = 64 << 10;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct CheckpointStatus {
    pub checkpoint_bytes: u64,
    pub hard_limit_bytes: u64,
    /// Logical journal entry bytes, including keys, terms and command tags.
    pub retained_bytes: u64,
    pub applied_bytes: u64,
    pub checkpointing: bool,
    pub checkpoint_error: Option<String>,
    pub receiving_snapshot: Option<Position>,
    pub last_installed_snapshot: Option<Position>,
}

impl CheckpointStatus {
    pub fn due(&self) -> bool {
        crate::retention::checkpoint_due(self.applied_bytes, self.checkpoint_bytes)
    }
    pub fn full(&self) -> bool {
        !crate::retention::admit(self.retained_bytes, self.hard_limit_bytes)
    }
    pub(crate) fn stall(&self) -> Option<String> {
        if let Some(error) = &self.checkpoint_error {
            let prefix = if self.full() { "log limit reached, writes paused" } else { "checkpoint retry pending" };
            return Some(format!("{prefix}: {error}"));
        }
        if self.full() {
            return Some(if self.checkpointing {
                "log limit reached, waiting for checkpoint publication"
            } else if !self.due() {
                "log limit reached, waiting for replication or application of retained entries"
            } else {
                "log limit reached, waiting for checkpoint"
            }.into());
        }
        None
    }
}

/// Persisted in the hashed manifest. The setting is part of the ordered
/// history, so replay, promotion and snapshot installation agree on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Seal {
    pub fingerprint: [u8; 32],
    pub checkpoint_bytes: u64,
}
impl Default for Seal {
    fn default() -> Self {
        Self { fingerprint: [0; 32], checkpoint_bytes: DEFAULT_CHECKPOINT_BYTES }
    }
}

#[derive(Clone, Copy, Default)]
struct Point {
    seal: Seal,
    // Logical bytes of e<big-endian index> + term + tagged command. Subtract
    // two offsets modulo 2^64, even across a lifetime-counter rollover. The
    // retained span itself fits in memory and cannot reach 2^64 bytes.
    offset: u64,
}

struct Direct {
    index: u64,
    head: Point,
    // During inspection this pins the committed point below a pending
    // tail. After direct ownership is confirmed it pins a concurrent cut.
    frozen: Option<(u64, Point)>,
}

#[derive(Default)]
pub(crate) struct History {
    base: u64,
    anchor: Point,
    suffix: VecDeque<Point>,
    direct: Option<Direct>,
    // Exclusive end. A setting can arrive while an older cut is sealing.
    local_default_until: Option<u64>,
    // Sparse ordered changes. Admission needs every pending shrink, even
    // when followed by a pending raise. Never rescan the data suffix.
    settings: VecDeque<(u64, u64)>,
}
impl History {
    pub fn local_policy(&mut self, view: View<'_>, group: u64) -> std::io::Result<()> {
        // A pre-upgrade checkpoint cannot distinguish a saved explicit
        // 256 MiB from the old default. Preserve that saved number.
        if self.base == 0 || self.anchor.seal.checkpoint_bytes == DEFAULT_CHECKPOINT_BYTES
            && view.enrolled(policy_key(group, self.base))?
        {
            self.local_default_until = Some(u64::MAX);
        }
        Ok(())
    }

    pub fn local_default(&self, index: u64) -> bool {
        self.local_default_until.is_some_and(|end| index < end)
    }

    pub fn policy_change(&self, group: u64, cut: u64) -> raft_store::journal::CheckpointMarkers {
        let marker = |index| (index != 0 && self.local_default(index)).then(|| policy_key(group, index));
        raft_store::journal::CheckpointMarkers {
            previous: marker(self.base),
            selected: marker(cut),
        }
    }

    pub fn update(&self, status: &mut CheckpointStatus, applied: u64) {
        // While an incoming generation is being selected its cut may already
        // be durable, but the application has not yet published the new head.
        let limit = if self.local_default(applied) {
            DEFAULT_LOCAL_CHECKPOINT_BYTES
        } else {
            self.point(applied).unwrap_or(&self.anchor).seal.checkpoint_bytes
        };
        status.checkpoint_bytes = limit;
        let admission = self.settings.iter().rev()
            .take_while(|(i, _)| *i > applied)
            .fold(limit, |smallest, &(_, next)| smallest.min(next));
        status.hard_limit_bytes = admission.saturating_add(admission.max(1 << 20));
        status.applied_bytes = self.bytes(applied);
        status.retained_bytes = self.retained();
    }
    pub fn recover(state: &SavedState<Vec<u8>>, seal: Seal) -> Result<Self, String> {
        let mut history = Self::begin(state.snap_index, seal, false)?;
        history.extend(state, None)?;
        Ok(history)
    }

    pub fn begin(base: u64, seal: Seal, direct: bool) -> Result<Self, String> {
        if seal.checkpoint_bytes == 0 {
            return Err("invalid checkpoint byte limit".into());
        }
        let anchor = Point { seal, offset: 0 };
        Ok(Self {
            base, anchor,
            direct: direct.then_some(Direct { index: base, head: anchor, frozen: None }),
            ..Self::default()
        })
    }

    pub fn last(&self) -> u64 {
        self.direct.as_ref().map_or(self.base + self.suffix.len() as u64, |d| d.index)
    }

    /// A readdress can commit the pending tail. Before then its smallest
    /// setting bounds admission. No per-entry offsets or settings are needed.
    pub fn pending(&mut self, index: u64, limit: Option<u64>) {
        if let Some(direct) = &mut self.direct {
            direct.frozen.get_or_insert((direct.index, direct.head));
            if let Some(limit) = limit {
                if self.settings.front().is_none_or(|&(_, prior)| limit < prior) {
                    self.settings.clear();
                    self.settings.push_back((index, limit));
                }
            }
        }
    }

    pub fn direct(&mut self) {
        if let Some(direct) = &mut self.direct {
            direct.frozen = None;
        } else {
            let index = self.last();
            let head = *self.suffix.back().unwrap_or(&self.anchor);
            self.direct = Some(Direct { index, head, frozen: None });
            self.suffix = VecDeque::new();
        }
        self.settings = VecDeque::new();
    }

    /// The direct writer never replaces a suffix. Preserve the exact
    /// point selected under the disk lock while sealing runs without it.
    pub fn freeze(&mut self, cut: u64) -> Result<Seal, String> {
        let direct = self.direct.as_mut().ok_or("expected a direct log")?;
        if cut != direct.index {
            return Err("checkpoint does not cover the applied head".into());
        }
        direct.frozen = Some((cut, direct.head));
        Ok(direct.head.seal)
    }

    pub fn for_raft(&mut self, state: &SavedState<Vec<u8>>) -> Result<(), String> {
        self.local_default_until = None;
        if self.direct.is_some() {
            let restored = Self::recover(state, self.anchor.seal)?;
            if restored.seal(self.last())? != self.seal(self.last())?
                || restored.bytes(self.last()) != self.retained()
            {
                return Err("direct log changed during handoff".into());
            }
            *self = restored;
        } else {
            self.extend(state, None)?;
        }
        Ok(())
    }

    fn point(&self, index: u64) -> Option<&Point> {
        if let Some(direct) = &self.direct {
            if index == direct.index {
                return Some(&direct.head);
            }
            if let Some((i, point)) = &direct.frozen {
                if *i == index {
                    return Some(point);
                }
            }
        }
        match index.checked_sub(self.base)? {
            0 => Some(&self.anchor),
            i => self.suffix.get((i - 1) as usize),
        }
    }
    pub fn seal(&self, index: u64) -> Result<Seal, String> {
        self.point(index).map(|p| p.seal).ok_or_else(|| "position outside retained history".into())
    }
    pub fn bytes(&self, index: u64) -> u64 {
        self.point(index).map_or(0, |p| p.offset.wrapping_sub(self.anchor.offset))
    }
    pub fn retained(&self) -> u64 {
        self.bytes(self.last())
    }

    /// Recompute an evicted prefix from journal bytes, never from the
    /// application's receipts. The caller owns the journal lease.
    pub fn fingerprint(&self, view: View<'_>, index: u64) -> std::io::Result<[u8; 32]> {
        if let Some(point) = self.point(index) {
            return Ok(point.seal.fingerprint);
        }
        let mut digest = self.anchor.seal.fingerprint;
        for row in view.entries(self.base, index)? {
            let row = row?;
            let at = Position { index: row.index, term: row.term };
            let entry = OrderedEntry::decode(row.command()).map_err(crate::inspection::invalid)?;
            digest = entry.fingerprint(at, digest);
        }
        Ok(digest)
    }

    /// A reopen at a different address while over the hard limit is rare.
    /// Locate the crossing command instead of retaining an offset per entry.
    pub fn admit_control(&self, view: View<'_>, usage: &CheckpointStatus, bytes: u64)
        -> std::io::Result<bool>
    {
        let retained = usage.retained_bytes;
        let limit = usage.hard_limit_bytes;
        if self.direct.is_none() || crate::retention::admit(retained, limit) {
            return Ok(self.control_fits(retained, limit, bytes));
        }
        let mut offset = 0u64;
        for row in view.entries(self.base, self.last())? {
            offset = offset.saturating_add(ENTRY_BYTES - 1 + row?.command().len() as u64);
            if offset >= limit {
                return Ok(retained.saturating_sub(offset).saturating_add(bytes) <= CONTROL_RESERVE);
            }
        }
        Ok(false)
    }

    /// Normal admission permits one crossing request (which can itself be
    /// larger than the limit). Bound *further* growth by internal controls
    /// even across shutdown, elections, or a permanent checkpoint failure.
    /// Reconstruct the excess from durable offsets, never a volatile counter.
    pub fn control_fits(&self, retained: u64, limit: u64, bytes: u64) -> bool {
        if crate::retention::admit(retained, limit) {
            return true;
        }
        let offset = |p: &Point| p.offset.wrapping_sub(self.anchor.offset);
        let crossing = self.suffix.partition_point(|p| offset(p) < limit);
        self.suffix.get(crossing).is_some_and(|p| {
            retained.saturating_sub(offset(p)).saturating_add(bytes) <= CONTROL_RESERVE
        })
    }

    pub fn extend(&mut self, state: &SavedState<Vec<u8>>, from: Option<u64>) -> Result<(), String> {
        if self.base != state.snap_index {
            return Err("history and journal snapshot boundaries differ".into());
        }
        if let Some(index) = from {
            let n = index.checked_sub(self.base + 1).ok_or("replacement before checkpoint")?;
            if n > self.suffix.len() as u64 {
                return Err("gap before history replacement".into());
            }
            self.suffix.truncate(n as usize);
            while self.settings.back().is_some_and(|&(i, _)| i >= index) {
                self.settings.pop_back();
            }
        }
        for (term, bytes) in &state.entries[self.suffix.len()..] {
            let index = self.base + self.suffix.len() as u64 + 1;
            self.append(Position { index, term: *term }, bytes)?;
        }
        Ok(())
    }

    pub fn append<'a>(&mut self, at: Position, bytes: &'a [u8]) -> Result<crate::wire::HashedEntry<'a>, String> {
        if at.index != self.last() + 1 {
            return Err("gap before journal entry".into());
        }
        let mut next = *self.point(self.last()).expect("history head");
        let entry = OrderedEntry::decode(bytes)?;
        let saved = crate::wire::HashedEntry::new(entry, at, next.seal.fingerprint);
        next.seal.fingerprint = saved.digest();
        if let Some(limit) = entry.checkpoint_bytes() {
            if let Some(end) = &mut self.local_default_until {
                *end = (*end).min(at.index);
            }
            next.seal.checkpoint_bytes = limit;
            if self.direct.is_none() { self.settings.push_back((at.index, limit)); }
        }
        next.offset = next.offset.wrapping_add(ENTRY_BYTES - 1 + bytes.len() as u64);
        if let Some(direct) = &mut self.direct {
            direct.index = at.index;
            direct.head = next;
        } else {
            self.suffix.push_back(next);
        }
        Ok(saved)
    }

    pub fn compact(&mut self, cut: u64, seal: Seal, keep: bool) -> Result<(), String> {
        if keep {
            self.anchor = *self.point(cut).ok_or("checkpoint outside retained history")?;
            if self.anchor.seal != seal {
                return Err("checkpoint cumulative prefix mismatch".into());
            }
            let count = crate::retention::drain_count(self.base, cut, self.last() - self.base)
                .ok_or("checkpoint beyond retained suffix")?;
            if let Some(direct) = &mut self.direct {
                direct.frozen = None;
            } else {
                self.suffix.drain(..count as usize);
            }
            while self.settings.front().is_some_and(|&(i, _)| i <= cut) {
                self.settings.pop_front();
            }
        } else {
            self.anchor = Point { seal, offset: 0 };
            self.suffix.clear();
            self.settings.clear();
        }
        if !self.local_default(cut) {
            self.local_default_until = None;
        }
        self.base = cut;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_later_legacy_cut_cannot_inherit_the_earlier_implicit_default() {
        use raft_store::{base::MemBase, journal::Journal, Hard, Identity, Record, SnapRef};
        let id = Identity { site: 1, partition: 7, fingerprint: 77, format: 1 };
        let mut log = Journal::create(Box::new(MemBase::new()), &id, b"direct").unwrap();
        let cut = |index| Record {
            snapshot: Some(SnapRef { index, term: 1, image: Some(format!("{index}-1.img")), keep: true }),
            ..Record::default()
        };
        log.stream();
        let append = |log: &mut Journal, commit, bytes| {
            log.append(Hard { term: 1, vote: 1, commit }, bytes).0.unwrap();
        };
        let restore = |log: &Journal| {
            let mut history = History::begin(log.state.snap_index, Seal::default(), true).unwrap();
            history.local_policy(log.view(), 7).unwrap();
            history
        };
        append(&mut log, 1, vec![0]);
        let initial = restore(&log);
        log.persist_checkpoint(cut(1), initial.policy_change(7, 1)).unwrap();
        assert!(restore(&log).local_default(1));
        // The old writer selects an explicit 256 MiB in its own checkpoint
        // batch. It knows nothing about the descriptor of the previous cut.
        append(&mut log, 2, [&[3][..], &DEFAULT_CHECKPOINT_BYTES.to_be_bytes()].concat());
        log.persist(cut(2)).unwrap();
        assert!(log.view().enrolled(policy_key(7, 1)).unwrap());
        assert!(!restore(&log).local_default(2));
    }

    #[test]
    fn streamed_pending_tail_keeps_only_commit_and_lowest_limit_until_handoff() {
        let mut state = SavedState::new(1);
        let mut sparse = History::begin(0, Seal::default(), true).unwrap();
        for index in 1..=4096 {
            let limit = if index == 2 { 4096_u64 } else { 65536 };
            let raw = [&[3][..], &limit.to_be_bytes()].concat();
            if index > 1 {
                sparse.pending(index, Some(limit));
            }
            sparse.append(Position { index, term: 1 }, &raw).unwrap();
            state.entries.push((1, raw));
            assert!(sparse.suffix.is_empty());
            assert!(sparse.settings.len() <= 1);
        }
        let mut expected = CheckpointStatus::default();
        let mut actual = CheckpointStatus::default();
        let dense = History::recover(&state, Seal::default()).unwrap();
        dense.update(&mut expected, 1);
        sparse.update(&mut actual, 1);
        assert_eq!(actual.hard_limit_bytes, (1 << 20) + 4096);
        assert_eq!(actual, expected);
        assert_eq!(sparse.seal(1).unwrap(), dense.seal(1).unwrap());
        sparse.for_raft(&state).unwrap();
        assert_eq!(sparse.settings, dense.settings);
        for index in 1..=4096 {
            assert_eq!(sparse.seal(index).unwrap(), dense.seal(index).unwrap());
        }
    }

    #[test]
    fn pending_minimum_survives_restart_and_follows_suffix_replacement_and_trimming() {
        let setting = |value: u64| (1, [&[3][..], &value.to_be_bytes()].concat());
        let mut state = SavedState::new(1);
        state.entries = vec![setting(8192), setting(4096), setting(16384)];
        let mut history = History::recover(&state, Seal::default()).unwrap();
        let usage = |history: &History, applied| {
            let mut status = CheckpointStatus::default();
            history.update(&mut status, applied);
            (status.checkpoint_bytes, status.hard_limit_bytes)
        };
        assert_eq!(usage(&history, 0), (DEFAULT_CHECKPOINT_BYTES, (1 << 20) + 4096));
        assert_eq!(usage(&history, 1), (8192, (1 << 20) + 4096));
        assert_eq!(usage(&history, 3), (16384, (1 << 20) + 16384));
        state.entries.truncate(1);
        state.entries.push(setting(32768));
        history.extend(&state, Some(2)).unwrap();
        assert_eq!(usage(&history, 1), (8192, (1 << 20) + 8192));
        history.compact(1, history.seal(1).unwrap(), true).unwrap();
        assert_eq!(history.settings.len(), 1);
        assert_eq!(usage(&history, 2), (32768, (1 << 20) + 32768));
        history.compact(5, Seal::default(), false).unwrap();
        assert!(history.settings.is_empty());
    }

    #[test]
    fn election_noops_consume_space_for_optional_controls_after_a_crossing_command() {
        let mut state = SavedState::new(1);
        let limit = 4096;
        let mut command = vec![3; limit as usize * 2];
        command[0] = 1;
        state.entries.push((1, command));
        let history = History::recover(&state, Seal::default()).unwrap();
        assert!(history.control_fits(history.retained(), limit, ENTRY_BYTES));
        for term in 2..2 + CONTROL_RESERVE / ENTRY_BYTES {
            state.entries.push((term, vec![0]));
        }
        // The cap survives a restart. Trimming the original command makes
        // room, and an overwrite can also reclaim the uncommitted suffix.
        let mut history = History::recover(&state, Seal::default()).unwrap();
        assert!(!history.control_fits(history.retained(), limit, ENTRY_BYTES));
        assert!(history.control_fits(history.bytes(1), limit, ENTRY_BYTES));
        history.compact(1, history.seal(1).unwrap(), true).unwrap();
        assert!(history.control_fits(history.retained(), limit, ENTRY_BYTES));
    }
}
