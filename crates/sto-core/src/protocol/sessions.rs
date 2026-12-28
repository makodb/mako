//! Database-issued transaction identities. The replicated book has no clock
//! or transport dependency. Its changes are staged before atomic publication.
use crate::protocol::{
    journal::{Entry, Record, TransactionId},
    verified::sessions::{self as policy, Admission},
    wire::{Error, ErrorCode, GatewayReceipt, Result},
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

// Keep the existing high-bit gateway convention. The tag is meaningful only
// with the one-owner journal. Legacy clients can use all 64 bits elsewhere.
const TAG: u64 = 3 << 62;
/// Only proposal construction and the local volatile log read the clock.
pub fn now_ms() -> Result<u64> {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| invalid("session clock before epoch"))?
        .as_millis();
    u64::try_from(ms)
        .ok()
        .filter(|v| *v > 0)
        .ok_or_else(|| invalid("invalid session clock"))
}
pub fn numbered(id: u64) -> bool {
    id & TAG == TAG
}

pub fn issued_id(position: u64) -> Result<u64> {
    if position == 0 || position & TAG != 0 {
        return Err(Error::new(ErrorCode::Capacity, "session ID exhausted"));
    }
    Ok(TAG | position)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub idle_ms: u64,
    pub window: u32,
    pub max_sessions: u32,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            idle_ms: 30 * 60 * 1000,
            window: 128,
            max_sessions: 4096,
        }
    }
}
impl Limits {
    // One atomic change can remove a window of result and receipt keys.
    // Bound the resulting batch even if the user later lowers the limit.
    pub const MAX_WINDOW: u32 = 65_536;
    pub fn validate(self) -> Result<()> {
        if self.idle_ms == 0
            || !(1..=Self::MAX_WINDOW).contains(&self.window)
            || self.max_sessions == 0
        {
            return Err(Error::new(ErrorCode::Invalid, "invalid session limits"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    Client,
    Gateway,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub high: u64,
    pub limits: Limits,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Live {
    pub kind: Kind,
    pub ack: u64,
    pub last_ms: u64,
    pub revision: u64,
    /// Gateway BEGIN/END group operations. Storage commands commit separately.
    pub group: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Command {
    Open(Kind),
    Configure(Limits),
    Expire {
        session: u64,
        revision: u64,
    },
    Respond {
        receipt: Box<GatewayReceipt>,
        previous_group: u64,
        group: u64,
    },
    /// A separately requested resolution or replay is also client activity.
    Touch {
        session: u64,
        number: u64,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Stamp {
    pub now_ms: u64,
    pub acknowledged: u64,
    /// Window under which a still-running body was admitted. A concurrent
    /// decrease applies to new bodies, never to their eventual registration.
    pub admitted_window: u32,
}
impl Stamp {
    pub fn at(now_ms: u64) -> Self {
        Self {
            now_ms,
            ..Self::default()
        }
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Book {
    // Derived from the database schema on open, never from a client ID.
    #[serde(skip)]
    multi_owner: bool,
    pub header: Header,
    pub live: BTreeMap<u64, Live>,
    /// Terminal responses without a storage registration, keyed by number.
    /// A separate key avoids rewriting a whole window on every request.
    pub replies: BTreeMap<(u64, u64), GatewayReceipt>,
    /// Derived on load. Physical lanes are not independent number spaces.
    numbers: BTreeMap<(u64, u64), TransactionId>,
}

#[derive(Default)]
pub struct Change {
    pub header: Header,
    pub update: Option<(u64, Option<Live>)>,
    pub remove: Vec<TransactionId>,
    pub remove_receipts: bool,
    pub reply: Option<GatewayReceipt>,
    pub remove_replies: Vec<(u64, u64)>,
}
type Entries = BTreeMap<TransactionId, Entry>;

fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::Invalid, message)
}
pub fn busy() -> Error {
    Error::new(
        ErrorCode::SessionBusy,
        "session admission limit or pending operation",
    )
}
fn refuse(a: Admission) -> Result<()> {
    match a {
        Admission::Unissued => Err(invalid("unissued session or zero number")),
        Admission::Expired => Err(Error::new(ErrorCode::SessionExpired, "session expired")),
        Admission::Old => Err(Error::new(
            ErrorCode::OldNumber,
            "transaction number acknowledged",
        )),
        Admission::Busy => Err(busy()),
        Admission::Start | Admission::Retry => Ok(()),
    }
}

impl Book {
    pub fn for_database(single: bool) -> Self {
        Self {
            multi_owner: !single,
            ..Self::default()
        }
    }
    pub fn managed(&self, id: u64) -> bool {
        !self.multi_owner && numbered(id)
    }
    pub fn unchanged(&self) -> Change {
        Change {
            header: self.header,
            ..Change::default()
        }
    }
    pub fn registered(&self, session: u64, n: u64) -> Option<TransactionId> {
        self.numbers.get(&(session, n)).copied()
    }
    fn number(&self, id: TransactionId) -> Option<TransactionId> {
        self.registered(id.incarnation, id.attempt)
    }
    fn through(&self, session: u64, through: u64) -> impl Iterator<Item = TransactionId> + '_ {
        self.numbers
            .range((session, 0)..=(session, through))
            .map(|(_, id)| *id)
    }
    fn unfinished(&self, entries: &Entries, session: u64, through: u64) -> bool {
        self.through(session, through)
            .any(|id| !policy::terminal(entries[&id].policy_state()))
    }
    fn active(&self, session: u64, n: u64) -> Result<&Live> {
        let live = self.live.get(&session);
        refuse(policy::admit(
            numbered(session) && session <= self.header.high,
            live.is_some(),
            live.map_or(0, |s| s.ack),
            n,
            self.header.limits.window,
            true,
        ))?;
        Ok(live.expect("admitted session"))
    }
    /// Queries above the prefix may refer to a delayed first message. A
    /// missing registration is unknown even outside today's admission window.
    pub fn check_request(&self, session: u64, n: u64) -> Result<()> {
        self.active(session, n).map(|_| ())
    }
    pub fn gateway_group(&self, entries: &Entries, session: u64, n: u64) -> Result<u64> {
        let live = self.active(session, n)?;
        if live.kind != Kind::Gateway {
            return Err(invalid("wrong session kind"));
        }
        // The group may have changed since an unacknowledged request.
        // Retry with its exact token, including after a lost closing reply.
        Ok(self
            .replies
            .get(&(session, n))
            .or_else(|| {
                let id = self.registered(session, n)?;
                entries[&id].participant.as_ref()?.receipt.as_ref()
            })
            .map_or(live.group, |receipt| receipt.request.session))
    }
    pub fn check_lookup(&self, id: TransactionId) -> Result<()> {
        if self.managed(id.incarnation) {
            self.active(id.incarnation, id.attempt)?;
            if self.number(id).is_some_and(|known| known != id) {
                return Err(Error::new(
                    ErrorCode::Conflict,
                    "another stream owns this number",
                ));
            }
        }
        Ok(())
    }
    fn acknowledge(
        &self,
        entries: &Entries,
        session: u64,
        n: u64,
        sent: u64,
        admitted_window: u32,
    ) -> Result<(Live, Admission)> {
        let mut live = self.active(session, n)?.clone();
        if sent >= n {
            return Err(invalid("acknowledgement includes the current request"));
        }
        let crosses = sent > live.ack && self.unfinished(entries, session, sent);
        live.ack = policy::advance(live.ack, sent, crosses).ok_or_else(busy)?;
        let retained =
            self.numbers.contains_key(&(session, n)) || self.replies.contains_key(&(session, n));
        if admitted_window > Limits::MAX_WINDOW {
            return Err(invalid("invalid admission window"));
        }
        let window = self.header.limits.window.max(admitted_window);
        let admission = policy::admit(true, true, live.ack, n, window, retained);
        refuse(admission)?;
        Ok((live, admission))
    }

    fn update(&self, entries: &Entries, session: u64, live: Option<Live>) -> Change {
        let expired = live.is_none();
        let ack = live.as_ref().map_or(u64::MAX, |s| s.ack);
        let remove = self
            .through(session, ack)
            .filter(|id| policy::discard(entries[id].policy_state(), id.attempt, ack, expired))
            .collect();
        let remove_replies = self
            .replies
            .range((session, 0)..=(session, ack))
            .filter(|((_, n), _)| policy::discard_reply(*n, ack, expired))
            .map(|(&key, _)| key)
            .collect();
        Change {
            header: self.header,
            update: Some((session, live)),
            remove,
            remove_receipts: self.live[&session].kind == Kind::Gateway,
            reply: None,
            remove_replies,
        }
    }

    pub fn record(
        &self,
        entries: &Entries,
        record: &Record,
        stamp: Stamp,
        revision: u64,
    ) -> Result<Change> {
        let tx = record.transaction();
        let id = tx.id;
        if !self.managed(id.incarnation) {
            if let Record::Prepare {
                receipt: Some(receipt),
                ..
            } = record
            {
                if self.managed(receipt.request.client) {
                    return Err(invalid("numbered receipt without a session"));
                }
            }
            return Ok(self.unchanged());
        }
        if tx.members.len() != 1 || tx.member(id.coordinator).is_none() {
            return Err(invalid("numbered transactions require one owner"));
        }
        self.check_lookup(id)?;
        let (mut live, admission) = self.acknowledge(
            entries,
            id.incarnation,
            id.attempt,
            stamp.acknowledged,
            stamp.admitted_window,
        )?;
        if !policy::allow_record(
            admission,
            matches!(record, Record::Begin(_)),
            self.replies.contains_key(&(id.incarnation, id.attempt)),
        ) {
            return Err(Error::new(
                ErrorCode::Conflict,
                "number already finished or not registered",
            ));
        }
        if let Record::Prepare { receipt, .. } = record {
            if (live.kind == Kind::Gateway) != receipt.is_some()
                || receipt.as_ref().is_some_and(|r| {
                    (r.request.client, r.request.sequence) != (id.incarnation, id.attempt)
                })
            {
                return Err(Error::new(
                    ErrorCode::Conflict,
                    "gateway receipt does not identify this transaction",
                ));
            }
        }
        live.last_ms = live.last_ms.max(stamp.now_ms);
        live.revision = revision;
        Ok(self.update(entries, id.incarnation, Some(live)))
    }

    pub fn due(&self, entries: &Entries, session: u64, now_ms: u64, running: bool) -> bool {
        self.live.get(&session).is_some_and(|saved| {
            let idle = self.header.limits.idle_ms;
            policy::expire(now_ms, saved.last_ms, idle, true, running, false)
                && !self.unfinished(entries, session, u64::MAX)
        })
    }

    /// The leader assigns now_ms. No clock or local lease is consulted here.
    pub fn command(
        &self,
        entries: &Entries,
        command: &Command,
        stamp: Stamp,
        host_index: u64,
        revision: u64,
    ) -> Result<Change> {
        if self.multi_owner {
            return Err(invalid("session command on a multi-owner journal"));
        }
        let now_ms = stamp.now_ms;
        let mut change = self.unchanged();
        match command {
            Command::Open(kind) => {
                let id = issued_id(host_index)?;
                if !policy::allocate(
                    self.header.high,
                    id,
                    self.live.len(),
                    self.header.limits.max_sessions,
                ) {
                    return Err(busy());
                }
                change.header.high = id;
                change.update = Some((
                    id,
                    Some(Live {
                        kind: *kind,
                        ack: 0,
                        last_ms: now_ms,
                        revision,
                        group: 0,
                    }),
                ));
            }
            Command::Configure(limits) => {
                limits.validate()?;
                change.header.limits = *limits;
            }
            Command::Touch { session, number } => {
                let mut live = if stamp.acknowledged == 0 {
                    // An explicit lookup may concern a yet unseen number
                    // outside the current admission window.
                    self.active(*session, *number)?.clone()
                } else {
                    self.acknowledge(
                        entries,
                        *session,
                        *number,
                        stamp.acknowledged,
                        stamp.admitted_window,
                    )?
                    .0
                };
                live.last_ms = live.last_ms.max(now_ms);
                live.revision = revision;
                return Ok(self.update(entries, *session, Some(live)));
            }
            Command::Expire { session, revision } => {
                if let Some(saved) = self.live.get(session) {
                    if policy::expire(
                        now_ms,
                        saved.last_ms,
                        self.header.limits.idle_ms,
                        saved.revision == *revision,
                        false,
                        self.unfinished(entries, *session, u64::MAX),
                    ) {
                        return Ok(self.update(entries, *session, None));
                    }
                }
            }
            Command::Respond {
                receipt,
                previous_group,
                group,
            } => {
                let request = &receipt.request;
                let n = request.sequence;
                let session = request.client;
                let (mut live, admission) = self.acknowledge(
                    entries,
                    session,
                    n,
                    stamp.acknowledged,
                    stamp.admitted_window,
                )?;
                if self.replies.get(&(session, n)) == Some(receipt) {
                    return Ok(self.update(entries, session, Some(live)));
                }
                if live.kind != Kind::Gateway || admission != Admission::Start {
                    return Err(Error::new(
                        ErrorCode::Conflict,
                        "gateway request already registered",
                    ));
                }
                // Only a successful grouping command changes group state.
                // A concurrent storage rejection must not overwrite it.
                if receipt.response.outcome == 1 {
                    if live.group != *previous_group {
                        return Err(Error::new(ErrorCode::Conflict, "gateway group changed"));
                    }
                    live.group = *group;
                }
                live.last_ms = live.last_ms.max(now_ms);
                live.revision = revision;
                live.validate_reply(session, n, receipt)?;
                let mut delta = self.update(entries, session, Some(live));
                delta.reply = Some((**receipt).clone());
                return Ok(delta);
            }
        }
        Ok(change)
    }

    pub fn publish(&mut self, change: Change, registration: Option<TransactionId>) {
        self.header = change.header;
        for key in change.remove_replies {
            self.replies.remove(&key);
        }
        if let Some(reply) = change.reply {
            self.replies
                .insert((reply.request.client, reply.request.sequence), reply);
        }
        for id in change.remove {
            self.numbers.remove(&(id.incarnation, id.attempt));
        }
        if let Some((id, live)) = change.update {
            if let Some(live) = live {
                self.live.insert(id, live);
            } else {
                self.live.remove(&id);
            }
        }
        if let Some(id) = registration.filter(|id| self.managed(id.incarnation)) {
            self.numbers.insert((id.incarnation, id.attempt), id);
        }
    }

    /// Validate the saved image independent of current limits. A lower limit
    /// applies to future work only. Expired or acknowledged results are invalid.
    pub fn restore(&mut self, entries: &Entries, revision: u64) -> Result<()> {
        self.numbers.clear();
        if self.multi_owner {
            if self.header != Header::default() || !self.live.is_empty() || !self.replies.is_empty()
            {
                return Err(invalid("session metadata on a multi-owner journal"));
            }
            return Ok(());
        }
        self.header.limits.validate()?;
        if self.header.high != 0 && self.header.high <= TAG {
            return Err(invalid("invalid session high watermark"));
        }
        for (&id, live) in &self.live {
            if id <= TAG
                || id > self.header.high
                || live.revision == 0
                || live.revision > revision
                || live.last_ms == 0
                || live.kind == Kind::Client && live.group != 0
            {
                return Err(invalid("invalid saved session identity or revision"));
            }
        }
        for (&(id, n), reply) in &self.replies {
            self.active(id, n)?.validate_reply(id, n, reply)?;
        }
        for (id, entry) in entries {
            let receipt = entry.participant.as_ref().and_then(|p| p.receipt.as_ref());
            if !numbered(id.incarnation) {
                if receipt.is_some_and(|r| numbered(r.request.client)) {
                    return Err(invalid("numbered receipt without a session"));
                }
                continue;
            }
            let live = self.active(id.incarnation, id.attempt)?;
            if entry.transaction.members.len() != 1
                || !entry.begun
                || id.attempt - live.ack > u64::from(Limits::MAX_WINDOW)
                || self.replies.contains_key(&(id.incarnation, id.attempt))
                || receipt.is_some_and(|r| {
                    live.kind != Kind::Gateway
                        || (r.request.client, r.request.sequence) != (id.incarnation, id.attempt)
                })
                || (live.kind == Kind::Gateway
                    && entry.participant.as_ref().is_some_and(|p| {
                        (p.rows.is_some() || p.rows_digest.is_some()) && p.receipt.is_none()
                    }))
                || self
                    .numbers
                    .insert((id.incarnation, id.attempt), *id)
                    .is_some()
            {
                return Err(invalid("invalid numbered transaction"));
            }
        }
        Ok(())
    }
}

impl Live {
    fn validate_reply(&self, id: u64, n: u64, receipt: &GatewayReceipt) -> Result<()> {
        let r = &receipt.request;
        let p = &receipt.response;
        if self.kind != Kind::Gateway
            || r.client != id
            || r.sequence != n
            || n <= self.ack
            || n - self.ack > u64::from(Limits::MAX_WINDOW)
            || p.client != id
            || p.sequence != r.sequence
            || !matches!(p.outcome, 1..=3)
            || (p.outcome == 1 && !matches!(r.kind, 20..=22))
            || r.key.len() > 64
            || r.value.len() > 8000
            || !p.value.is_empty()
        {
            return Err(invalid("invalid saved gateway reply"));
        }
        Ok(())
    }
}

/// A local guard starts before the first body instruction, earlier than
/// durable Begin (which requires a frozen member set and commit timestamp).
#[derive(Default, Clone)]
pub struct Running(Arc<Mutex<Leases>>);
#[derive(Default)]
struct Leases {
    active: BTreeMap<(u64, u64), (TransactionId, u64, u32)>,
    expiring: BTreeMap<u64, u64>,
    term: u64,
}
impl Leases {
    fn observe_term(&mut self, term: u64) -> bool {
        if self.term < term {
            // The new authority has passed a read barrier. A proposal from
            // a prior term is already reflected in the book or discarded.
            self.expiring.clear();
            self.term = term;
        }
        self.term == term
    }
}
pub struct Reservation {
    running: Running,
    id: TransactionId,
    pub live: Live,
    pub reply: Option<GatewayReceipt>,
    pub saved: Option<TransactionId>,
}
impl Drop for Reservation {
    fn drop(&mut self) {
        self.running
            .0
            .lock()
            .active
            .remove(&(self.id.incarnation, self.id.attempt));
    }
}

impl Running {
    pub fn check_packet(&self, book: &Book, id: TransactionId, body: bool) -> Result<()> {
        book.check_lookup(id)?;
        if body && book.managed(id.incarnation) {
            let leases = self.0.lock();
            let held = leases
                .active
                .get(&(id.incarnation, id.attempt))
                .is_some_and(|(owner, ..)| *owner == id);
            let control = book.replies.contains_key(&(id.incarnation, id.attempt));
            if !policy::execute_body(held, book.number(id).is_some(), control) {
                return Err(busy());
            }
        }
        Ok(())
    }

    /// Call while holding the book lock. A prior-term expiry cannot survive
    /// the new leader's read barrier without having already applied.
    pub fn reserve(
        &self,
        book: &Book,
        entries: &Entries,
        id: TransactionId,
        ack: u64,
        kind: Kind,
        term: u64,
    ) -> Result<Reservation> {
        let mut leases = self.0.lock();
        let (live, _) = book.acknowledge(entries, id.incarnation, id.attempt, ack, 0)?;
        if live.kind != kind {
            return Err(invalid("wrong session kind"));
        }
        let key = (id.incarnation, id.attempt);
        if !leases.observe_term(term)
            || leases.expiring.get(&id.incarnation) == Some(&term)
            || leases
                .active
                .range((id.incarnation, 0)..=(id.incarnation, u64::MAX))
                .any(|((_, other), (_, prefix, _))| {
                    !policy::compatible(id.attempt, ack, *other, *prefix)
                })
        {
            return Err(busy());
        }
        let saved = book.number(id);
        leases
            .active
            .insert(key, (id, ack, book.header.limits.window));
        Ok(Reservation {
            running: self.clone(),
            id,
            live,
            reply: book.replies.get(&key).cloned(),
            saved,
        })
    }
    pub fn stamp(&self, id: TransactionId, now_ms: u64) -> Stamp {
        self.number_stamp((id.incarnation, id.attempt), Some(id), now_ms)
    }
    /// A gateway replay can be served by a different physical lane. Only
    /// the single active reservation for this number can advance its prefix.
    pub fn command_stamp(&self, command: &Command, now_ms: u64) -> Stamp {
        let key = match command {
            Command::Respond { receipt, .. } => (receipt.request.client, receipt.request.sequence),
            Command::Touch { session, number } => (*session, *number),
            _ => return Stamp::at(now_ms),
        };
        self.number_stamp(key, None, now_ms)
    }
    fn number_stamp(&self, key: (u64, u64), owner: Option<TransactionId>, now_ms: u64) -> Stamp {
        let leases = self.0.lock();
        match leases.active.get(&key) {
            Some(&(current, acknowledged, admitted_window))
                if owner.is_none_or(|id| id == current) =>
            {
                Stamp {
                    now_ms,
                    acknowledged,
                    admitted_window,
                }
            }
            _ => Stamp::at(now_ms),
        }
    }
    pub fn begin_expiry(
        &self,
        book: &Book,
        entries: &Entries,
        session: u64,
        time: u64,
        term: u64,
    ) -> bool {
        let mut leases = self.0.lock();
        let running = leases
            .active
            .range((session, 0)..=(session, u64::MAX))
            .next()
            .is_some();
        if !leases.observe_term(term)
            || leases.expiring.get(&session) == Some(&term)
            || !book.due(entries, session, time, running)
        {
            return false;
        }
        leases.expiring.insert(session, term);
        true
    }
    pub fn end_expiry(&self, session: u64, term: u64) {
        let mut leases = self.0.lock();
        if leases.expiring.get(&session) == Some(&term) {
            leases.expiring.remove(&session);
        }
    }
}

pub trait Sessions: Send + Sync {
    /// Reject retired numbers before a volatile stream can answer or execute.
    fn check_packet(&self, id: TransactionId, body: bool) -> Result<()>;
    fn limits(&self) -> Result<Limits>;
    fn configure(&self, limits: Limits) -> Result<()>;
    fn open(&self, kind: Kind) -> Result<u64>;
    fn gateway_group(&self, session: u64, number: u64) -> Result<u64>;
    fn touch(&self, session: u64, number: u64) -> Result<()>;
    /// The caller holds the normal transaction admission permit for `term`.
    fn reserve(&self, id: TransactionId, ack: u64, kind: Kind, term: u64) -> Result<Reservation>;
    fn respond(&self, receipt: GatewayReceipt, previous_group: u64, group: u64) -> Result<()>;
    fn expire_up_to(&self, limit: usize) -> Result<usize>;
    fn expire_idle(&self) -> Result<usize> {
        self.expire_up_to(usize::MAX)
    }
}
