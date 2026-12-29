//! One nonblocking data budget per group, shared by voters, learners and
//! snapshot workers. Permits travel with the job, including after a worker
//! is retired. Empty heartbeats and votes do not consume data permits.
use super::*;
use srpc::request_queue::{ByteBudget, BytePermit};

const WINDOW: usize = 64 << 20;
// Upper bounds for fixed-width bincode framing. An append adds one term,
// command variant and length per entry. A chunk also carries its file name.
const HEADER: usize = 1024;
const ENTRY: usize = 32;
const _: () = assert!(crate::MAX_COMMAND_BYTES + HEADER + ENTRY <= WINDOW);

struct Destination {
    peer: u16,
    next: u64,
    ordinal: Option<usize>,
    cached: Option<(usize, usize)>,
    permit: Option<BytePermit>,
}

/// Reuse one array for selection and lookup, including in the common
/// three- and five-replica cases that send every write as soon as it arrives.
#[derive(Default)]
pub(super) struct Grants {
    first: u16,
    destinations: Vec<Destination>,
}
impl Grants {
    pub(super) fn add(
        &mut self,
        peer: u16,
        next: u64,
        ordinal: Option<usize>,
        cached: Option<(usize, usize)>,
    ) {
        self.destinations.push(Destination {
            peer,
            next,
            ordinal,
            cached,
            permit: None,
        });
    }

    pub(super) fn take(&mut self, peer: u16) -> Option<BytePermit> {
        let i = self
            .destinations
            .binary_search_by_key(&peer.wrapping_sub(self.first), |d| {
                d.peer.wrapping_sub(self.first)
            })
            .ok()?;
        self.destinations[i].permit.take()
    }
}

#[derive(Clone, Copy)]
struct BatchLimit {
    entries: u64,
    missed: bool,
}
impl Default for BatchLimit {
    fn default() -> Self {
        Self {
            entries: BATCH_ENTRIES,
            missed: false,
        }
    }
}

pub(super) struct Outbound {
    bytes: ByteBudget,
    first: u16,
    limits: BTreeMap<u16, BatchLimit>,
    spare: Grants,
}
impl Default for Outbound {
    fn default() -> Self {
        Self {
            bytes: ByteBudget::new(WINDOW),
            first: 0,
            limits: BTreeMap::new(),
            spare: Grants::default(),
        }
    }
}

impl Outbound {
    pub(super) fn start_round(&mut self) -> Grants {
        std::mem::take(&mut self.spare)
    }

    pub(super) fn recycle(&mut self, mut grants: Grants) {
        grants.destinations.clear();
        self.spare = grants;
    }

    pub(super) fn limit(&self, peer: u16) -> u64 {
        self.limits.get(&peer).copied().unwrap_or_default().entries
    }

    /// Back off from the number actually attempted, even when the byte
    /// limit made that number much smaller than the configured entry cap.
    pub(super) fn observe(&mut self, peer: u16, count: u64, reply: &Result<Response, String>) {
        if count == 0 {
            return;
        }
        match reply {
            // A full peer can save through the election no-op and refuse a
            // later write in the same batch. Pressure grants no credit. Send
            // a shorter prefix so a successful retry can unlock the commit.
            Ok(Response::Pressure { .. }) if count > 1 => {
                let limit = self.limits.entry(peer).or_default();
                limit.entries = count / 2;
                limit.missed = false;
            }
            Err(_) if count > 1 => {
                let limit = self.limits.entry(peer).or_default();
                if limit.missed {
                    limit.entries = count / 2;
                }
                limit.missed = !limit.missed;
            }
            Ok(Response::Append { accepted: true, .. }) => {
                if let Some(limit) = self.limits.get_mut(&peer) {
                    limit.missed = false;
                    limit.entries = (limit.entries * 2).min(BATCH_ENTRIES);
                    if limit.entries == BATCH_ENTRIES {
                        self.limits.remove(&peer);
                    }
                }
            }
            _ => {}
        }
    }

    // Charge before cloning any command vectors. A single command may exceed
    // the normal batch limit. For a longer suffix reserve the worst case
    // without scanning the log a second time.
    fn cost(core: &RaftCore<Command>, next: u64, limit: u64, chunk: usize) -> usize {
        if next < core.raft_log_.base() {
            return HEADER + 4096 + chunk;
        }
        let first = core
            .raft_log_
            .get(next)
            .expect("retained entry")
            .payload_bytes();
        let count = limit.min(core.raft_log_.last_index() - next + 1);
        if count == 1 || first > BATCH_BYTES {
            HEADER + ENTRY + first as usize
        } else {
            HEADER + ENTRY * count as usize + BATCH_BYTES as usize
        }
    }

    pub(super) fn reserve(
        &mut self,
        core: &mut RaftCore<Command>,
        chunk: usize,
        mut grants: Grants,
    ) -> Grants {
        // Give the first deferred destination first choice in the next round.
        // Stop at a miss so a stream of small sends cannot starve a large one.
        grants.first = self.first;
        grants
            .destinations
            .sort_unstable_by_key(|d| d.peer.wrapping_sub(self.first));
        for d in &mut grants.destinations {
            let limit = self.limit(d.peer);
            // A peer below the retained base can receive either a cached
            // append or a snapshot chunk. Both share this same window.
            let mut cost = Self::cost(core, d.next, limit, chunk);
            if let Some((count, payload)) = d.cached {
                cost = cost.max(HEADER + ENTRY * count + payload);
            }
            let Some(permit) = self.bytes.reserve(cost) else {
                self.first = d.peer;
                break;
            };
            if let Some(ordinal) = d.ordinal {
                core.peers_.set_batch_limit(ordinal, limit);
            }
            d.permit = Some(permit);
        }
        grants
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_window_rotates_through_a_full_group_including_snapshot_jobs() {
        let mut core = RaftCore::new();
        let chunk = 1 << 20;
        core.raft_log_
            .append(Command::Data(vec![1; chunk].into()).entry(1));
        let mut outbound = Outbound::default();
        // Even peers need an image, odd peers need the one retained row.
        let candidates = |mut grants: Grants| {
            for p in 1..=1023u16 {
                grants.add(p, u64::from(p % 2), None, None);
            }
            grants
        };
        let mut reached = BTreeSet::new();
        for _ in 0..17 {
            let waiting = candidates(outbound.start_round());
            let mut jobs = outbound.reserve(&mut core, chunk, waiting);
            let workers: Vec<_> = (1..=1023u16)
                .filter_map(|peer| {
                    let permit = jobs.take(peer)?;
                    assert!(jobs.take(peer).is_none());
                    reached.insert(peer);
                    Some(permit)
                })
                .collect();
            assert_eq!(workers.len(), 63); // 64 chunks plus framing do not fit
            outbound.recycle(jobs);
            // A new worker generation cannot spend the old workers' permits.
            let waiting = candidates(outbound.start_round());
            let denied = outbound.reserve(&mut core, chunk, waiting);
            assert!(denied.destinations.iter().all(|d| d.permit.is_none()));
            outbound.recycle(denied);
            drop(workers);
            assert!(outbound.bytes.reserve(WINDOW).is_some());
        }
        assert_eq!(reached.len(), 1023);
    }

    #[test]
    fn retry_size_tracks_actual_payload_and_only_success_recovers_it() {
        let mut window = Outbound::default();
        let lost = Err("timeout".into());
        for size in [8, 4, 2] {
            let cap = window.limit(7);
            window.observe(7, size, &lost);
            assert_eq!(window.limit(7), cap);
            window.observe(7, size, &lost);
            assert_eq!(window.limit(7), size / 2);
            assert_eq!(window.limit(8), BATCH_ENTRIES);
        }
        for _ in 0..3 {
            window.observe(7, 1, &lost);
        }
        let success = Ok(Response::Append {
            accepted: true,
            last: 9,
            term: 1,
            installed: true,
            compacted: None,
        });
        window.observe(7, 0, &success);
        assert_eq!(window.limit(7), 1);
        for _ in 0..15 {
            window.observe(7, window.limit(7), &success);
        }
        assert_eq!(window.limit(7), BATCH_ENTRIES);
        assert!(window.limits.is_empty());
    }

    #[test]
    fn pressure_retries_a_shorter_prefix_without_waiting_for_a_timeout() {
        let mut window = Outbound::default();
        let pressure = Ok(Response::Pressure {
            term: 2,
            reason: "log limit".into(),
        });
        for (count, retry) in [(7, 3), (3, 1), (1, 1)] {
            window.observe(7, count, &pressure);
            assert_eq!(window.limit(7), retry);
            assert_eq!(window.limit(8), BATCH_ENTRIES);
        }
    }
}
