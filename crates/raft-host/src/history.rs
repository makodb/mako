//! One authenticated accumulator at the snapshot and one per retained entry.
//! Both writers extend it from the *journal's* exact tagged bytes. Application
//! receipts never seed the journal side of an ownership comparison.
use crate::{OrderedEntry, Position};
use raft_store::SavedState;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const DEFAULT_CHECKPOINT_BYTES: u64 = 256 << 20;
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

#[derive(Default)]
pub(crate) struct History {
    base: u64,
    anchor: Point,
    suffix: VecDeque<Point>,
    // Sparse ordered changes. Admission needs every pending shrink, even
    // when followed by a pending raise. Never rescan the data suffix.
    settings: VecDeque<(u64, u64)>,
}
impl History {
    pub fn update(&self, status: &mut CheckpointStatus, applied: u64) {
        // While an incoming generation is being selected its cut may already
        // be durable, but the application has not yet published the new head.
        let limit = self.point(applied).unwrap_or(&self.anchor).seal.checkpoint_bytes;
        status.checkpoint_bytes = limit;
        let admission = self.settings.iter().rev()
            .take_while(|(i, _)| *i > applied)
            .fold(limit, |smallest, &(_, next)| smallest.min(next));
        status.hard_limit_bytes = admission.saturating_add(admission.max(1 << 20));
        status.applied_bytes = self.bytes(applied);
        status.retained_bytes = self.retained();
    }
    pub fn recover(state: &SavedState<Vec<u8>>, seal: Seal) -> Result<Self, String> {
        if seal.checkpoint_bytes == 0 {
            return Err("invalid checkpoint byte limit".into());
        }
        let mut history = Self {
            base: state.snap_index,
            anchor: Point { seal, offset: 0 },
            suffix: VecDeque::with_capacity(state.entries.len()),
            settings: VecDeque::new(),
        };
        history.extend(state, None)?;
        Ok(history)
    }

    fn point(&self, index: u64) -> Option<&Point> {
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
        self.suffix.back().map_or(0, |p| p.offset.wrapping_sub(self.anchor.offset))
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
        if at.index != self.base + self.suffix.len() as u64 + 1 {
            return Err("gap before journal entry".into());
        }
        let mut next = *self.suffix.back().unwrap_or(&self.anchor);
        let entry = OrderedEntry::decode(bytes)?;
        let saved = crate::wire::HashedEntry::new(entry, at, next.seal.fingerprint);
        next.seal.fingerprint = saved.digest();
        if let Some(limit) = entry.checkpoint_bytes() {
            next.seal.checkpoint_bytes = limit;
            self.settings.push_back((at.index, limit));
        }
        next.offset = next.offset.wrapping_add(ENTRY_BYTES - 1 + bytes.len() as u64);
        self.suffix.push_back(next);
        Ok(saved)
    }

    pub fn compact(&mut self, cut: u64, seal: Seal, keep: bool) -> Result<(), String> {
        if keep {
            self.anchor = *self.point(cut).ok_or("checkpoint outside retained history")?;
            if self.anchor.seal != seal {
                return Err("checkpoint cumulative prefix mismatch".into());
            }
            let count = crate::retention::drain_count(self.base, cut, self.suffix.len() as u64)
                .ok_or("checkpoint beyond retained suffix")?;
            self.suffix.drain(..count as usize);
            while self.settings.front().is_some_and(|&(i, _)| i <= cut) {
                self.settings.pop_front();
            }
        } else {
            self.anchor = Point { seal, offset: 0 };
            self.suffix.clear();
            self.settings.clear();
        }
        self.base = cut;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
