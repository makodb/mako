//! A slow install can outlive several automatic checkpoints. Keep one shared
//! window of already committed AppendEntries for receivers of an older image.
//! Never use this volatile window for recovery, elections or read authority.
use super::*;
use raft_core::send_capture::{capture, LogBatch};

const MAX_BYTES: u64 = 2 * crate::history::DEFAULT_CHECKPOINT_BYTES;
// Bound per-entry overhead even for very short commands. Leave room for
// two default-sized cuts of 256-byte records in the shared window.
const MAX_ENTRIES: u64 = MAX_BYTES / 256;

struct Saved {
    batch: LogBatch<Command>,
    fingerprint: [u8; 32],
    bytes: u64,
}

#[derive(Default)]
pub(super) struct CatchUp {
    // The offered cut pins the suffix until we have actual replication
    // credit through it. Simply sending the offer grants no credit.
    from: BTreeMap<u16, u64>,
    batches: BTreeMap<u64, Saved>,
    bytes: u64,
}

impl CatchUp {
    pub fn offer(&mut self, peer: u16, index: u64) {
        self.from.insert(peer, index);
    }

    pub fn finish(&mut self, peer: u16) {
        if self.from.remove(&peer).is_some() && self.from.is_empty() {
            *self = Self::default();
        }
    }

    pub fn matched(&mut self, peer: u16, end: u64, committed: u64) {
        if end >= committed {
            self.finish(peer);
        } else if let Some(at) = self.from.get_mut(&peer) {
            *at = (*at).max(end);
        }
    }

    // Called immediately before the verified core forgets its prefix. Copy
    // verified batches, including their exact predecessor term and digest,
    // while the log still owns those entries. Data payloads are immutable Arcs.
    pub fn preserve(
        &mut self,
        core: &RaftCore<Command>,
        history: &crate::history::History,
        cut: u64,
        max_command_bytes: u64,
    ) -> Result<(), String> {
        let Some(&oldest) = self.from.values().min() else {
            return Ok(());
        };
        let mut previous = core.snapidx_.max(oldest);
        if previous >= cut {
            return Ok(());
        }
        let size = history.bytes(cut) - history.bytes(previous);
        if !self.make_room(oldest, previous, cut, size) {
            return Ok(());
        }
        while previous < cut {
            let batch = capture(
                core,
                previous + 1,
                (cut - previous).min(64) as usize,
                max_command_bytes,
            )
            .ok_or("cannot capture checkpoint suffix")?;
            let end = previous + batch.entries.len() as u64;
            if end <= previous || end > cut || end > batch.commit {
                return Err("invalid checkpoint suffix capture".into());
            }
            let fingerprint = history.seal(previous)?.fingerprint;
            let bytes = history.bytes(end) - history.bytes(previous);
            self.batches.insert(
                previous,
                Saved {
                    batch,
                    fingerprint,
                    bytes,
                },
            );
            self.bytes += bytes;
            previous = end;
        }
        Ok(())
    }

    fn make_room(&mut self, oldest: u64, previous: u64, cut: u64, size: u64) -> bool {
        if cut - previous > MAX_ENTRIES || size > MAX_BYTES {
            // An oversized gap requires another full image. Retain no partial
            // chain, and never backpressure the journal for a slow receiver.
            *self = Self::default();
            return false;
        }
        while let Some((&start, saved)) = self.batches.first_key_value() {
            let end = start + saved.batch.entries.len() as u64;
            if end > oldest && cut - start <= MAX_ENTRIES && self.bytes + size <= MAX_BYTES {
                break;
            }
            self.bytes -= saved.bytes;
            self.batches.pop_first();
        }
        true
    }

    /// Only an acknowledged position can start another append. If the
    /// receiver fell out of the window, use the ordinary snapshot path.
    fn saved(&self, peer: u16, term: u64, matched: u64) -> Option<&Saved> {
        if matched < *self.from.get(&peer)? {
            return None;
        }
        let (_, saved) = self.batches.range(..=matched).next_back()?;
        let batch = &saved.batch;
        let end = batch.previous + batch.entries.len() as u64;
        if term != batch.term || end <= matched {
            return None;
        }
        Some(saved)
    }

    /// Size the outgoing permit before cloning any command vectors.
    pub fn payload(&self, peer: u16, term: u64, matched: u64) -> Option<(usize, usize)> {
        let saved = self.saved(peer, term, matched)?;
        let count = saved.batch.entries.len();
        let bytes = saved.bytes - count as u64 * crate::history::ENTRY_BYTES;
        Some((count, bytes as usize))
    }

    pub fn append(&self, peer: u16, term: u64, matched: u64) -> Option<(Request, u64)> {
        let saved = self.saved(peer, term, matched)?;
        let batch = &saved.batch;
        let end = batch.previous + batch.entries.len() as u64;
        Some((
            Request::Append {
                term,
                previous: Position {
                    index: batch.previous,
                    term: batch.previous_term,
                },
                fingerprint: Some(saved.fingerprint),
                commit: batch.commit,
                batch: Batch(batch.entries.clone()),
            },
            end,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cached() -> CatchUp {
        let mut window = CatchUp::default();
        window.offer(2, 7);
        window.offer(3, 8);
        for previous in [7, 8] {
            let batch = LogBatch {
                term: 4,
                previous,
                previous_term: 3,
                commit: 9,
                entries: vec![(3, Command::Noop)],
            };
            window.batches.insert(
                previous,
                Saved {
                    batch,
                    fingerprint: [1; 32],
                    bytes: 18,
                },
            );
            window.bytes += 18;
        }
        window
    }

    #[test]
    fn no_credit_from_an_offer_and_no_reuse_after_a_term_change() {
        let mut window = cached();
        assert!(window.append(2, 4, 6).is_none());
        assert!(window.append(3, 4, 7).is_none());
        assert!(window.append(2, 5, 7).is_none());
        let (_, end) = window.append(2, 4, 7).unwrap();
        assert_eq!(end, 8);
        window.matched(2, 8, 9);
        assert!(window.append(2, 4, 7).is_none());
        window.matched(2, 9, 9);
        assert!(window.append(3, 4, 8).is_some());
        window.finish(3);
        assert!(window.batches.is_empty());
        assert_eq!(window.bytes, 0);
    }

    #[test]
    fn a_default_cut_of_small_writes_fits_after_a_snapshot_offer() {
        let mut window = CatchUp::default();
        let previous = 17;
        window.offer(2, previous);
        // One ordinary automatic cut can cover far more commands than a
        // single RPC or a small test checkpoint.
        for payload in [256, 1024] {
            let entry = crate::history::ENTRY_BYTES + payload;
            let entries = crate::history::DEFAULT_CHECKPOINT_BYTES.div_ceil(entry);
            assert!(window.make_room(previous, previous, previous + entries, entries * entry));
            assert_eq!(window.from.get(&2), Some(&previous));
        }
    }

    #[test]
    fn evict_complete_batches_at_both_window_limits() {
        for (cut, bytes) in [(10, MAX_BYTES - 35), (8 + MAX_ENTRIES, 18)] {
            let mut window = cached();
            assert!(window.make_room(7, 9, cut, bytes));
            assert!(window.append(2, 4, 7).is_none());
            assert_eq!(window.append(3, 4, 8).unwrap().1, 9);
            assert_eq!(window.bytes, 18);
        }
        for (cut, bytes) in [(10, MAX_BYTES + 1), (10 + MAX_ENTRIES, 18)] {
            let mut window = cached();
            assert!(!window.make_room(7, 9, cut, bytes));
            assert!(window.batches.is_empty());
            assert_eq!(window.bytes, 0);
        }
    }
}
