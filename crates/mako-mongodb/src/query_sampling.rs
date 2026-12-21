//! Single-member query sampling. Admission is per collection. The foreground
//! never waits for storage. The maintenance worker publishes bounded batches.
use crate::{
    error::Result,
    parameters::Limits,
    plan_cache::Invalidation,
    storage::{Store, Worker},
};
use bson::{doc, DateTime, Document, Uuid};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard,
    },
    time::Instant,
};

const MAX_PENDING_BYTES: usize = 16 * 1024 * 1024;
const MAX_SAMPLE_BYTES: usize = 512 * 1024;
const MAX_FLUSH_BYTES: usize = 2 * 1024 * 1024;
const MAX_PENDING: usize = 8192;

pub(crate) struct Sample {
    pub id: Uuid,
    pub expires: i64,
    pub bytes: Vec<u8>,
}

struct Collection {
    uuid: Uuid,
    rate: f64,
    started: DateTime,
    last: Instant,
    credit: f64,
    ready: bool,
    counts: [i64; 2],
    bytes: [i64; 2],
}

impl Collection {
    fn admit(&mut self, now: Instant) -> bool {
        if !self.ready {
            return false;
        }
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.credit = (self.credit + elapsed * self.rate).min(self.rate.max(1.0));
        if self.credit < 1.0 {
            return false;
        }
        self.credit -= 1.0;
        true
    }
}

struct State {
    configured: BTreeMap<String, Collection>,
    pending: VecDeque<Arc<Sample>>,
    bytes: usize,
    refreshed: Instant,
    written: Instant,
    purged: Instant,
}

impl Default for State {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            configured: BTreeMap::new(),
            pending: VecDeque::new(),
            bytes: 0,
            refreshed: now,
            written: now,
            purged: now,
        }
    }
}

#[derive(Default)]
pub(crate) struct Sampler {
    enabled: AtomicBool,
    state: Mutex<State>,
}

pub(crate) struct Ticket<'a> {
    namespace: String,
    uuid: Uuid,
    name: &'a str,
}

impl Sampler {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn configure(&self, ns: &str, uuid: Uuid, rate: Option<f64>) {
        let mut state = self.state();
        let previous = state.configured.remove(ns).filter(|c| c.uuid == uuid);
        if let Some(rate) = rate {
            let mut entry = previous.unwrap_or_else(|| Collection {
                uuid,
                rate,
                started: DateTime::now(),
                last: Instant::now(),
                credit: 1.0,
                ready: false,
                counts: [0; 2],
                bytes: [0; 2],
            });
            entry.rate = rate;
            state.configured.insert(ns.into(), entry);
        }
        self.enabled
            .store(!state.configured.is_empty(), Ordering::Release);
    }

    pub(crate) fn invalidate(&self, changes: &[Invalidation]) {
        if !self.enabled.load(Ordering::Acquire) {
            return;
        }
        let mut state = self.state();
        for change in changes {
            match change {
                Invalidation::Database(db) => {
                    state
                        .configured
                        .retain(|ns, _| ns.split_once('.').is_none_or(|(d, _)| d != db));
                }
                Invalidation::Drop(db, name) => {
                    state.configured.remove(&format!("{db}.{name}"));
                }
                Invalidation::Rename(db, from, to) => {
                    state.configured.remove(&format!("{db}.{from}"));
                    state.configured.remove(&format!("{db}.{to}"));
                }
                _ => (),
            }
        }
        self.enabled
            .store(!state.configured.is_empty(), Ordering::Release);
    }

    pub(crate) fn begin<'a>(&self, command: &'a Document) -> Option<Ticket<'a>> {
        if !self.enabled.load(Ordering::Acquire) {
            return None;
        }
        let name = crate::command::command_name(command).ok()?;
        if !matches!(name, "find" | "update") || command.contains_key("autocommit") {
            return None;
        }
        let db = command.get_str("$db").ok()?;
        let collection = command.get_str(name).ok()?;
        let namespace = format!("{db}.{collection}");
        let mut state = self.state();
        let entry = state.configured.get_mut(&namespace)?;
        entry.admit(Instant::now()).then_some(Ticket {
            namespace,
            uuid: entry.uuid,
            name,
        })
    }

    pub(crate) fn complete(
        &self,
        ticket: Ticket<'_>,
        command: &Document,
        reply: &Document,
        limits: &Limits,
    ) {
        if reply.get_f64("ok") != Ok(1.0) || reply.contains_key("writeErrors") {
            return;
        }
        let Ticket {
            namespace,
            uuid,
            name,
        } = ticket;
        let write = usize::from(name == "update");
        // Retain only sampled request fields. Never copy the session,
        // authentication metadata, cluster clock or the result documents.
        let mut cmd = Document::new();
        let keys: &[&str] = if write == 1 {
            &[
                "update",
                "updates",
                "ordered",
                "let",
                "bypassDocumentValidation",
            ]
        } else {
            &["filter", "collation", "let"]
        };
        for key in keys {
            if let Some(value) = command.get(*key) {
                cmd.insert(*key, value.clone());
            }
        }
        let id = Uuid::new();
        let expires = DateTime::now()
            .timestamp_millis()
            .saturating_add(limits.sample_lifetime_ms());
        let row = doc! {"_id":id, "ns":&namespace, "collectionUuid":uuid, "cmdName":name,
        "cmd":cmd, "expireAt": DateTime::from_millis(expires)};
        let Ok(bytes) = crate::codec::encode(&row) else {
            return;
        };
        if bytes.len() > MAX_SAMPLE_BYTES {
            return;
        }
        let mut state = self.state();
        if state.pending.len() >= MAX_PENDING || state.bytes + bytes.len() > MAX_PENDING_BYTES {
            return;
        }
        let Some(entry) = state
            .configured
            .get_mut(&namespace)
            .filter(|c| c.uuid == uuid)
        else {
            return;
        };
        entry.counts[write] = entry.counts[write].saturating_add(1);
        entry.bytes[write] = entry.bytes[write].saturating_add(bytes.len() as i64);
        state.bytes += bytes.len();
        state
            .pending
            .push_back(Arc::new(Sample { id, expires, bytes }));
    }

    pub(crate) fn operations(&self, routed: bool) -> Vec<Document> {
        self.state()
            .configured
            .iter()
            .filter(|(_, entry)| entry.ready)
            .map(|(ns, entry)| {
                let mut row = doc! {"desc":"query analyzer", "ns":ns, "collUuid":entry.uuid,
                "startTime":entry.started, "sampledReadsCount":entry.counts[0],
                "sampledWritesCount":entry.counts[1]};
                if routed {
                    row.insert("samplesPerSecond", entry.rate);
                } else {
                    row.insert("sampledReadsBytes", entry.bytes[0]);
                    row.insert("sampledWritesBytes", entry.bytes[1]);
                }
                row
            })
            .collect()
    }

    pub(crate) fn tick(&self, store: &Store, worker: &mut Worker, limits: &Limits) -> Result<()> {
        let now = Instant::now();
        let (refresh, write) = limits.sample_intervals();
        let (entries, purge) = {
            let mut state = self.state();
            if now.duration_since(state.refreshed) >= refresh {
                state.refreshed = now;
                for entry in state.configured.values_mut() {
                    entry.ready = true;
                }
            }
            let purge =
                limits.ttl_enabled() && now.duration_since(state.purged) >= limits.ttl_interval();
            let mut entries = Vec::new();
            if now.duration_since(state.written) >= write || state.bytes >= MAX_FLUSH_BYTES {
                let mut bytes = 0;
                for item in state.pending.iter().take(128) {
                    bytes += item.bytes.len();
                    if bytes > MAX_FLUSH_BYTES {
                        break;
                    }
                    entries.push(item.clone());
                }
                if entries.is_empty() {
                    state.written = now;
                }
            }
            (entries, purge)
        };
        // Never take the catalog gate with the sampler mutex held. Keep
        // entries queued until their transaction has committed successfully.
        if purge || !entries.is_empty() {
            let Some(more) = store.write_samples(worker, &entries, purge)? else {
                return Ok(());
            };
            let mut state = self.state();
            for _ in &entries {
                let front = state.pending.pop_front().expect("one sampler writer");
                state.bytes -= front.bytes.len();
            }
            if state.pending.is_empty() {
                state.written = now;
            }
            if purge && !more {
                state.purged = now;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn sampler_fractional_credit_and_visibility() {
        let sampler = Sampler::default();
        sampler.configure("shop.items", Uuid::new(), Some(0.5));
        let mut state = sampler.state();
        let entry = state.configured.get_mut("shop.items").unwrap();
        let now = entry.last;
        assert!(!entry.admit(now));
        entry.ready = true;
        assert!(entry.admit(now));
        assert!(!entry.admit(now));
        assert!(!entry.admit(now + Duration::from_secs(1)));
        assert!(entry.admit(now + Duration::from_secs(2)));
        assert!(entry.admit(now + Duration::from_secs(21)));
        assert!(!entry.admit(now + Duration::from_secs(21)));
    }

    #[test]
    fn sampler_admission_is_revoked_at_ddl_commit() {
        let limits = Limits::default();
        let sampler = Sampler::default();
        let ns = "shop.items";
        let request =
            doc! {"find":"items","filter":{"stock":4},"$db":"shop","lsid":{"id":Uuid::new()}};
        let reply = doc! {"ok":1.0};
        for change in [
            Invalidation::Drop("shop".into(), "items".into()),
            Invalidation::Rename("shop".into(), "items".into(), "orders".into()),
            Invalidation::Database("shop".into()),
        ] {
            sampler.configure(ns, Uuid::new(), Some(2.0));
            sampler.state().configured.get_mut(ns).unwrap().ready = true;
            let ticket = sampler.begin(&request).unwrap();
            sampler.invalidate(&[change]);
            assert!(sampler.begin(&request).is_none());
            sampler.configure(ns, Uuid::new(), Some(1.0));
            sampler.complete(ticket, &request, &reply, &limits);
            assert!(sampler.state().pending.is_empty());
        }
        sampler.state().configured.get_mut(ns).unwrap().ready = true;
        let ticket = sampler.begin(&request).unwrap();
        sampler.complete(ticket, &request, &reply, &limits);
        let state = sampler.state();
        let row = crate::codec::decode(&state.pending[0].bytes).unwrap();
        assert_eq!(row.get_document("cmd"), Ok(&doc! {"filter":{"stock":4}}));
        assert_eq!(state.configured[ns].counts, [1, 0]);
    }
}
