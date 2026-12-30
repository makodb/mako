//! Database-issued transaction identities. The replicated book has no clock
//! or transport dependency. Its changes are staged before atomic publication.
use crate::protocol::{
    contracts::CommitPermit,
    journal::{Entry, Outcome, Record, TransactionId},
    verified::sessions::{self as policy, Admission},
    wire::{encoded_size, Error, ErrorCode, GatewayReceipt, GatewayRequest, Result},
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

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

/// Random and saved with the session. Two JSON-safe halves, zero if absent.
pub type Token = [u64; 2];

/// The full name of a session. An ID is a log position, so a lost log tail or
/// a node without persistence can issue it again. The token never repeats.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct SessionKey {
    pub id: u64,
    pub token: Token,
}
/// A legacy gateway identity has no token.
impl From<u64> for SessionKey {
    fn from(id: u64) -> Self {
        Self {
            id,
            token: Token::default(),
        }
    }
}

pub fn new_token() -> Result<Token> {
    use std::io::Read;
    let mut bytes = [0; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|e| Error::new(ErrorCode::Fatal, format!("session token entropy: {e}")))?;
    let (low, high) = bytes.split_at(8);
    let word = |half: &[u8]| u64::from_ne_bytes(half.try_into().expect("half a token"));
    // Zero means no token.
    Ok([word(low).max(1), word(high)])
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub idle_ms: u64,
    pub window: u32,
    pub max_sessions: u32,
    /// Saved results of one session. At the limit only the first gap may
    /// start. Retries and already running transactions can still finish.
    pub result_bytes: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            idle_ms: 30 * 60 * 1000,
            window: 128,
            max_sessions: 4096,
            result_bytes: 1024 * 1024,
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
            || self.result_bytes == 0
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
    pub token: Token,
    pub ack: u64,
    pub last_ms: u64,
    pub revision: u64,
    /// Gateway BEGIN/END group operations. Storage commands commit separately.
    pub group: u64,
    /// Encoded size of the saved results. Derived from them on load.
    #[serde(skip)]
    pub stored: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Command {
    /// The leader draws the token. Replicas save what the log says.
    Open {
        kind: Kind,
        token: Token,
    },
    Configure(Limits),
    Expire {
        session: u64,
        revision: u64,
    },
    Respond {
        token: Token,
        receipt: Box<GatewayReceipt>,
        previous_group: u64,
        group: u64,
    },
    /// Replaying a saved gateway reply is client activity.
    Touch {
        session: SessionKey,
        number: u64,
    },
    /// Close a number which never began. A registration ahead of this command
    /// in the log wins, and a Begin behind it is refused. Not an activity.
    Seal {
        session: SessionKey,
        number: u64,
    },
    /// The client gives up its session and every saved result in it.
    Close(SessionKey),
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

#[derive(Default, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Book {
    // Derived from the database schema on open, never from a client ID.
    #[serde(skip)]
    multi_owner: bool,
    pub header: Header,
    pub live: BTreeMap<u64, Live>,
    /// Final answers without a storage registration, keyed by number. None is
    /// the seal of a transaction that never began.
    /// A separate key avoids rewriting a whole window on every request.
    pub replies: BTreeMap<(u64, u64), Option<GatewayReceipt>>,
    /// Derived on load. Physical lanes are not independent number spaces.
    numbers: BTreeMap<(u64, u64), TransactionId>,
    /// Derived on load. The parts of `Live::stored`.
    sizes: BTreeMap<(u64, u64), u64>,
}

#[derive(Default)]
pub struct Change {
    pub header: Header,
    pub update: Option<(u64, Option<Live>)>,
    pub remove: Vec<TransactionId>,
    pub remove_receipts: bool,
    pub reply: Option<((u64, u64), Option<GatewayReceipt>)>,
    pub remove_replies: Vec<(u64, u64)>,
    /// This Begin replaces an aborted gateway run instead of repeating it.
    pub rerun: bool,
}
type Entries = BTreeMap<TransactionId, Entry>;
impl Change {
    /// The state this record continues from.
    pub fn prior<'a>(&self, entries: &'a Entries, id: TransactionId) -> Option<&'a Entry> {
        entries.get(&id).filter(|_| !self.rerun)
    }
}

/// Only a finished transaction holds a result. The bytes of a running one are
/// limited per transaction, and its rows go when it finishes.
fn result_size(entry: &Entry) -> Option<u64> {
    let participant = entry.participant.as_ref()?;
    let outcome = participant.outcome?;
    let mut size = encoded_size(entry).unwrap_or(0);
    // A committed receipt has its own saved copy as the reply cache.
    if outcome == Outcome::Commit {
        size += participant.receipt.as_ref().map_or(0, reply_size);
    }
    Some(size as u64)
}
fn reply_size(reply: &GatewayReceipt) -> usize {
    encoded_size(reply).unwrap_or(0)
}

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
        Admission::Unissued => Err(invalid("not a session ID or zero number")),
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
    /// An ID above the high mark was issued before the log lost its tail.
    /// It is expired, like one whose position another session now has.
    fn active(&self, session: SessionKey, n: u64) -> Result<&Live> {
        self.current(session.id, n, |live| {
            policy::same_token(live.token, session.token)
        })
    }
    fn current(&self, session: u64, n: u64, named: impl Fn(&Live) -> bool) -> Result<&Live> {
        let live = self.live.get(&session).filter(|live| named(live));
        refuse(policy::admit(
            numbered(session),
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
    pub fn check_request(&self, session: SessionKey, n: u64) -> Result<()> {
        self.active(session, n).map(|_| ())
    }
    /// A legacy ID can have the same high bits on a multi-owner log. It
    /// cannot stand in for a numbered request or accept a numbered key.
    pub fn check_receipt(&self, session: SessionKey, request: &GatewayRequest) -> Result<()> {
        if session.id != request.client {
            return Err(invalid("gateway receipt belongs to another session"));
        }
        if self.managed(request.client) {
            if self.active(session, request.sequence)?.kind != Kind::Gateway {
                return Err(invalid("wrong session kind"));
            }
        } else if session.token != Token::default() {
            return Err(invalid("numbered key for a legacy gateway request"));
        }
        Ok(())
    }
    /// True once the log says that this number never began.
    pub fn sealed(&self, session: u64, n: u64) -> bool {
        self.replies.get(&(session, n)) == Some(&None)
    }
    /// A finished gateway run which aborted. Its number is still open.
    fn abandoned(&self, entries: &Entries, session: u64, n: u64) -> Option<TransactionId> {
        let gateway = self.live.get(&session)?.kind == Kind::Gateway;
        self.registered(session, n)
            .filter(|id| policy::rerun(gateway, entries[id].policy_state()))
    }
    /// The saved registrations a finished session would still wait for.
    pub fn unresolved<'a>(
        &'a self,
        entries: &'a Entries,
        session: u64,
    ) -> impl Iterator<Item = &'a Entry> + 'a {
        self.through(session, u64::MAX)
            .map(|id| &entries[&id])
            .filter(|entry| !policy::terminal(entry.policy_state()))
    }
    pub fn gateway_group(&self, entries: &Entries, session: SessionKey, n: u64) -> Result<u64> {
        let live = self.active(session, n)?;
        let session = session.id;
        if live.kind != Kind::Gateway {
            return Err(invalid("wrong session kind"));
        }
        // The group may have changed since an unacknowledged request.
        // Retry with its exact token, including after a lost closing reply.
        Ok(self
            .replies
            .get(&(session, n))
            .and_then(Option::as_ref)
            .or_else(|| {
                let id = self.registered(session, n)?;
                entries[&id].participant.as_ref()?.receipt.as_ref()
            })
            .map_or(live.group, |receipt| receipt.request.session))
    }
    pub fn check_lookup(&self, id: TransactionId) -> Result<()> {
        if self.managed(id.incarnation) {
            self.active(id.session(), id.attempt)?;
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
        session: SessionKey,
        n: u64,
        sent: u64,
        admitted_window: u32,
        read_retry: bool,
    ) -> Result<(Live, Admission)> {
        let mut live = self.active(session, n)?.clone();
        let session = session.id;
        if sent >= n {
            return Err(invalid("acknowledgement includes the current request"));
        }
        let crosses = sent > live.ack && self.unfinished(entries, session, sent);
        live.ack = policy::advance(live.ack, sent, crosses).ok_or_else(busy)?;
        let retained = read_retry
            || self.numbers.contains_key(&(session, n))
            || self.replies.contains_key(&(session, n));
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
            remove_replies,
            ..Change::default()
        }
    }
    /// What the results use once a new acknowledgement has removed some.
    fn stored_after(&self, session: u64, ack: u64) -> u64 {
        let live = &self.live[&session];
        let freed: u64 = self
            .sizes
            .range((session, 0)..=(session, ack))
            .map(|(_, size)| size)
            .sum();
        live.stored - freed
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
        // A new descriptor under the number of an aborted gateway run starts
        // the next run. Repeating the old Begin still finds its own result.
        let abandoned = self
            .abandoned(entries, id.incarnation, id.attempt)
            .filter(|old| matches!(record, Record::Begin(_)) && entries[old].transaction != *tx);
        if abandoned.is_none() {
            self.check_lookup(id)?;
        }
        let (mut live, admission) = self.acknowledge(
            entries,
            id.session(),
            id.attempt,
            stamp.acknowledged,
            stamp.admitted_window,
            false,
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
        let mut change = self.update(entries, id.incarnation, Some(live));
        change.rerun = abandoned.is_some();
        change.remove.extend(abandoned);
        Ok(change)
    }

    pub fn due(&self, entries: &Entries, session: u64, now_ms: u64, running: bool) -> bool {
        self.idle(session, now_ms, running) && !self.unfinished(entries, session, u64::MAX)
    }
    /// Idle for long enough, though possibly held by an unresolved number.
    pub fn idle(&self, session: u64, now_ms: u64, running: bool) -> bool {
        self.live.get(&session).is_some_and(|saved| {
            let idle = self.header.limits.idle_ms;
            policy::expire(now_ms, saved.last_ms, idle, true, running, false)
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
            Command::Open { kind, token } => {
                if !policy::valid_token(*token) {
                    return Err(invalid("zero session token"));
                }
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
                        token: *token,
                        ack: 0,
                        last_ms: now_ms,
                        revision,
                        group: 0,
                        stored: 0,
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
                        false,
                    )?
                    .0
                };
                live.last_ms = live.last_ms.max(now_ms);
                live.revision = revision;
                return Ok(self.update(entries, session.id, Some(live)));
            }
            Command::Seal { session, number } => {
                let key = (session.id, *number);
                let live = self.active(*session, *number)?.clone();
                if live.kind != Kind::Client {
                    return Err(Error::new(
                        ErrorCode::Conflict,
                        "a gateway request is closed by its own reply",
                    ));
                }
                // The caller took this number earlier, whatever today's window.
                let choice = policy::admit(
                    true,
                    true,
                    live.ack,
                    *number,
                    Limits::MAX_WINDOW,
                    self.numbers.contains_key(&key) || self.replies.contains_key(&key),
                );
                refuse(choice)?;
                if policy::allow_reply(choice, false, self.replies.contains_key(&key)) {
                    change = self.update(entries, session.id, Some(live));
                    change.reply = Some((key, None));
                }
            }
            Command::Close(session) => {
                self.active(*session, u64::MAX)?;
                if !policy::close(false, self.unfinished(entries, session.id, u64::MAX)) {
                    return Err(busy());
                }
                return Ok(self.update(entries, session.id, None));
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
                token,
                receipt,
                previous_group,
                group,
            } => {
                let request = &receipt.request;
                let n = request.sequence;
                let session = request.client;
                let named = SessionKey {
                    id: session,
                    token: *token,
                };
                let (mut live, admission) = self.acknowledge(
                    entries,
                    named,
                    n,
                    stamp.acknowledged,
                    stamp.admitted_window,
                    false,
                )?;
                let saved = self.replies.get(&(session, n));
                if saved.and_then(Option::as_ref) == Some(receipt) {
                    return Ok(self.update(entries, session, Some(live)));
                }
                // The last of several aborted runs makes room for the answer.
                let abandoned = self.abandoned(entries, session, n);
                if live.kind != Kind::Gateway
                    || !policy::allow_reply(admission, abandoned.is_some(), saved.is_some())
                {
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
                delta.remove.extend(abandoned);
                delta.reply = Some(((session, n), Some((**receipt).clone())));
                return Ok(delta);
            }
        }
        Ok(change)
    }

    /// `registration` is the changed entry of a transaction record.
    pub fn publish(&mut self, change: Change, registration: Option<&Entry>) {
        self.header = change.header;
        if let Some((id, live)) = change.update {
            if let Some(live) = live {
                self.live.insert(id, live);
            } else {
                self.live.remove(&id);
            }
        }
        for key in change.remove_replies {
            self.replies.remove(&key);
            self.store(key, None);
        }
        for id in change.remove {
            let key = (id.incarnation, id.attempt);
            self.numbers.remove(&key);
            self.store(key, None);
        }
        if let Some((key, reply)) = change.reply {
            self.store(key, Some(reply.as_ref().map_or(0, reply_size) as u64));
            self.replies.insert(key, reply);
        }
        if let Some(entry) = registration {
            let id = entry.transaction.id;
            if self.managed(id.incarnation) {
                let key = (id.incarnation, id.attempt);
                self.numbers.insert(key, id);
                self.store(key, result_size(entry));
            }
        }
    }
    fn store(&mut self, key: (u64, u64), size: Option<u64>) {
        let old = match size {
            Some(size) => self.sizes.insert(key, size),
            None => self.sizes.remove(&key),
        };
        if let Some(live) = self.live.get_mut(&key.0) {
            live.stored = live.stored - old.unwrap_or(0) + size.unwrap_or(0);
        }
    }

    /// Validate the saved image independent of current limits. A lower limit
    /// applies to future work only. Expired or acknowledged results are invalid.
    pub fn restore(&mut self, entries: &Entries, revision: u64) -> Result<()> {
        self.numbers.clear();
        self.sizes.clear();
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
                || !policy::valid_token(live.token)
                || live.kind == Kind::Client && live.group != 0
            {
                return Err(invalid("invalid saved session identity or revision"));
            }
        }
        for (&(id, n), reply) in &self.replies {
            let live = self.current(id, n, |_| true)?;
            match reply {
                Some(reply) => live.validate_reply(id, n, reply)?,
                None if live.kind == Kind::Client
                    && policy::sealable(live.ack, n, Limits::MAX_WINDOW) => {}
                None => return Err(invalid("invalid saved seal")),
            }
        }
        for (id, entry) in entries {
            let receipt = entry.participant.as_ref().and_then(|p| p.receipt.as_ref());
            if !numbered(id.incarnation) {
                if receipt.is_some_and(|r| numbered(r.request.client)) {
                    return Err(invalid("numbered receipt without a session"));
                }
                continue;
            }
            let live = self.active(id.session(), id.attempt)?;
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
        let replies = self
            .replies
            .iter()
            .map(|(key, reply)| (*key, Some(reply.as_ref().map_or(0, reply_size) as u64)));
        let results = self
            .numbers
            .iter()
            .map(|(key, id)| (*key, result_size(&entries[id])));
        for (key, size) in replies.chain(results).collect::<Vec<_>>() {
            self.store(key, size);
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

/// An idle check carries the leader's time. An explicit close carries the
/// supplied token, which must match the live session at reservation.
pub enum EndSession {
    Idle(u64),
    Close(Token),
}

/// A local guard starts before the first body instruction, earlier than
/// durable Begin (which requires a frozen member set and commit timestamp).
#[derive(Default, Clone)]
pub struct Running(Arc<Mutex<Leases>>);
#[derive(Default)]
struct Leases {
    active: BTreeMap<(u64, u64), (TransactionId, u64, u32)>,
    /// Unlike a delivery, a participant may outlive a lost Complete reply.
    participants: BTreeSet<(u64, u64)>,
    expiring: BTreeMap<u64, u64>,
    // Read acknowledgements are carried by the next logged operation.
    // Until then enforce them on this authority, separately from the
    // replicated book. No response or row bytes live here.
    reads: BTreeMap<u64, ReadProgress>,
    term: u64,
}
#[derive(Default)]
struct ReadProgress {
    ack: u64,
    last_ms: u64,
    // Fence reuse as a mutation within the outstanding window.
    numbers: BTreeSet<u64>,
}
impl Leases {
    fn read_progress(&self, session: u64, number: u64) -> Result<Option<&ReadProgress>> {
        let read = self.reads.get(&session);
        if read.is_some_and(|p| number <= p.ack) {
            refuse(Admission::Old)?;
        }
        Ok(read)
    }

    fn crosses_participant(&self, session: u64, prefix: u64) -> bool {
        let first = self
            .participants
            .range((session, 0)..=(session, u64::MAX))
            .next()
            .map(|&(_, number)| number);
        policy::crosses_participant(prefix, first)
    }

    fn running(&self, session: u64) -> bool {
        self.active
            .range((session, 0)..=(session, u64::MAX))
            .next()
            .is_some()
            || self.crosses_participant(session, u64::MAX)
    }

    fn due(&self, book: &Book, entries: &Entries, session: u64, time: u64) -> bool {
        let running = self.running(session);
        book.due(entries, session, time, running)
            && self.reads.get(&session).is_none_or(|read| {
                policy::expire(
                    time,
                    read.last_ms,
                    book.header.limits.idle_ms,
                    true,
                    running,
                    false,
                )
            })
    }

    fn observe_term(&mut self, term: u64) -> bool {
        if self.term < term {
            // The new authority has passed a read barrier. A proposal from
            // a prior term is already reflected in the book or discarded.
            self.expiring.clear();
            self.reads.clear();
            self.term = term;
        }
        self.term == term
    }
}
pub struct Reservation {
    running: Running,
    pub term: u64,
    pub needs_prefix: bool,
    pub was_read: bool,
    pub id: TransactionId,
    pub live: Live,
    pub reply: Option<GatewayReceipt>,
    pub saved: Option<TransactionId>,
}
impl Reservation {
    /// Record only session progress. Keeping this outside the book is
    /// essential: replay and checkpoint images depend solely on the log.
    pub fn finish_read(&self) -> Result<()> {
        let time = now_ms()?;
        let mut leases = self.running.0.lock();
        if leases.term != self.term {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "read authority changed",
            ));
        }
        let read = leases.reads.entry(self.id.incarnation).or_default();
        read.ack = read.ack.max(self.live.ack);
        read.last_ms = read.last_ms.max(time);
        while read.numbers.first().is_some_and(|&n| n <= read.ack) {
            read.numbers.pop_first();
        }
        read.numbers.insert(self.id.attempt);
        Ok(())
    }

    /// Rollbacks before Begin only move the client's prefix. If the next
    /// number would be out of reach of Seal, log that prefix under the
    /// reservation before letting the client take the number.
    pub fn pending_prefix(&self, book: &Book) -> Result<Option<Command>> {
        if self.live.kind != Kind::Client {
            return Ok(None);
        }
        let session = self.id.session();
        let number = self.id.attempt;
        let logged = book.active(session, number)?.ack;
        Ok((!policy::sealable(logged, number, Limits::MAX_WINDOW))
            .then_some(Command::Touch { session, number }))
    }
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

/// Kept by the affine worker through installation or abort. This excludes
/// retirement, but a retry must be able to reserve the number and finish it.
pub struct ParticipantPin {
    running: Running,
    key: (u64, u64),
}
impl Drop for ParticipantPin {
    fn drop(&mut self) {
        self.running.0.lock().participants.remove(&self.key);
    }
}

impl Running {
    /// A current embedded read must not open or expire a session. While the
    /// application has a live one, use exactly the usual numbered reservation.
    /// Otherwise check capacity for a new client, without issuing any identity.
    /// The caller holds the book lock throughout.
    pub fn reserve_read(
        &self,
        book: &Book,
        entries: &Entries,
        id: Option<TransactionId>,
        ack: u64,
        term: u64,
    ) -> Result<Option<Reservation>> {
        let mut leases = self.0.lock();
        // A newer term won the race for the book. Retry this read
        // under fresh authority even if there is ample session capacity.
        if !leases.observe_term(term) {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "read authority changed",
            ));
        }
        let time = now_ms()?;
        if let Some(id) = id {
            if book.active(id.session(), id.attempt)?.kind != Kind::Client {
                return Err(invalid("wrong session kind"));
            }
            if leases.expiring.get(&id.incarnation) == Some(&term) {
                return Err(busy());
            }
            if !leases.due(book, entries, id.incarnation, time) {
                drop(leases);
                return self
                    .reserve(book, entries, id, ack, Kind::Client, term)
                    .map(Some);
            }
        }
        // As at Open, an idle session can make room. Leave its actual
        // retirement to the expiry timer or the next recoverable operation.
        let limit = book.header.limits.max_sessions as usize;
        if book.live.len() > limit
            || (book.live.len() == limit
                && !book.live.keys().any(|&id| {
                    leases.expiring.get(&id) != Some(&term) && leases.due(book, entries, id, time)
                }))
        {
            return Err(busy());
        }
        Ok(None)
    }

    /// The body reservation protects a new worker. A restored worker instead
    /// has an unresolved registration in the book. Called under the book lock.
    pub fn retain_participant(
        &self,
        book: &Book,
        entries: &Entries,
        id: TransactionId,
    ) -> Result<ParticipantPin> {
        book.check_request(id.session(), id.attempt)?;
        let key = (id.incarnation, id.attempt);
        let mut leases = self.0.lock();
        let admitted = leases
            .active
            .get(&key)
            .is_some_and(|(owner, ..)| *owner == id);
        let restoring = book.number(id) == Some(id) && entries[&id].unresolved();
        if !(admitted || restoring) || !leases.participants.insert(key) {
            return Err(busy());
        }
        Ok(ParticipantPin {
            running: self.clone(),
            key,
        })
    }

    pub fn check_packet(
        &self,
        book: &Book,
        entries: &Entries,
        id: TransactionId,
        body: bool,
    ) -> Result<()> {
        let leases = self.0.lock();
        let active = leases.active.get(&(id.incarnation, id.attempt));
        let held = active.is_some_and(|(owner, ..)| *owner == id);
        // Another run of a gateway request may use another lane. The aborted
        // run no longer owns the number.
        let abandoned = (body || held)
            && book
                .abandoned(entries, id.incarnation, id.attempt)
                .is_some();
        if abandoned {
            book.check_request(id.session(), id.attempt)?;
        } else {
            book.check_lookup(id)?;
        }
        leases.read_progress(id.incarnation, id.attempt)?;
        if body && book.managed(id.incarnation) {
            let control = book.replies.contains_key(&(id.incarnation, id.attempt));
            let registered = !abandoned && book.number(id).is_some();
            if !policy::execute_body(held, registered, control) {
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
        if !leases.observe_term(term) {
            return Err(busy());
        }
        let progress = leases.reads.get(&id.incarnation);
        let prefix = progress.map_or(0, |read| read.ack);
        if id.attempt <= prefix {
            book.check_request(id.session(), id.attempt)?;
            refuse(Admission::Old)?;
        }
        let ack = ack.max(prefix);
        let was_read = progress.is_some_and(|read| read.numbers.contains(&id.attempt));
        // A smaller budget or window cannot strand a read already admitted
        // on this authority. Replay never consults these volatile numbers.
        let (live, admission) =
            book.acknowledge(entries, id.session(), id.attempt, ack, 0, was_read)?;
        if live.kind != kind {
            return Err(invalid("wrong session kind"));
        }
        if !policy::within_budget(
            book.stored_after(id.incarnation, live.ack),
            book.header.limits.result_bytes,
            admission == Admission::Retry,
            live.ack,
            id.attempt,
        ) {
            return Err(busy());
        }
        let key = (id.incarnation, id.attempt);
        if leases.expiring.get(&id.incarnation) == Some(&term)
            || leases.crosses_participant(id.incarnation, live.ack)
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
            term,
            needs_prefix: kind == Kind::Client
                && !policy::sealable(
                    book.live[&id.incarnation].ack,
                    id.attempt,
                    Limits::MAX_WINDOW,
                ),
            was_read,
            id,
            live,
            reply: book.replies.get(&key).cloned().flatten(),
            saved,
        })
    }
    /// After the book has checked the session key, reject a late lookup
    /// even when the prefix has only arrived with a read so far.
    pub fn check_read_prefix(&self, session: u64, number: u64) -> Result<()> {
        self.0.lock().read_progress(session, number).map(|_| ())
    }
    /// An issued read has no recoverable outcome. Sealing it would create
    /// a spurious Abort and would write a record just for a result lookup.
    pub fn check_resolution(&self, id: TransactionId) -> Result<()> {
        if self
            .0
            .lock()
            .read_progress(id.incarnation, id.attempt)?
            .is_some_and(|read| read.numbers.contains(&id.attempt))
        {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "read not saved, try again",
            ));
        }
        Ok(())
    }
    pub fn stamp(&self, id: TransactionId, now_ms: u64) -> Stamp {
        self.number_stamp((id.incarnation, id.attempt), Some(id), now_ms)
    }
    /// A gateway replay can be served by a different physical lane. Only
    /// the single active reservation for this number can advance its prefix.
    pub fn command_stamp(&self, command: &Command, now_ms: u64) -> Stamp {
        let key = match command {
            Command::Respond { receipt, .. } => (receipt.request.client, receipt.request.sequence),
            Command::Touch { session, number } => (session.id, *number),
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
    pub fn is_running(&self, session: u64, number: u64) -> bool {
        let leases = self.0.lock();
        let key = (session, number);
        leases.active.contains_key(&key) || leases.participants.contains(&key)
    }
    pub fn holds_rows(&self, session: u64, number: u64) -> bool {
        self.0.lock().participants.contains(&(session, number))
    }
    /// Check the client's key and reserve removal against new bodies under
    /// the same book lock. Only timer candidates may already be absent.
    pub fn begin_expiry(
        &self,
        book: &Book,
        entries: &Entries,
        session: u64,
        end: EndSession,
        term: u64,
    ) -> Result<Option<(Command, Stamp)>> {
        let mut leases = self.0.lock();
        if !leases.observe_term(term) || leases.expiring.get(&session) == Some(&term) {
            return Ok(None);
        }
        let (command, time) = match end {
            EndSession::Close(token) => {
                let key = SessionKey { id: session, token };
                book.check_request(key, u64::MAX)?;
                if !policy::close(
                    leases.running(session),
                    book.unfinished(entries, session, u64::MAX),
                ) {
                    return Ok(None);
                }
                (Command::Close(key), now_ms()?)
            }
            EndSession::Idle(time) => {
                let Some(live) = book.live.get(&session) else {
                    return Ok(None);
                };
                if !leases.due(book, entries, session, time) {
                    return Ok(None);
                }
                (
                    Command::Expire {
                        session,
                        revision: live.revision,
                    },
                    time,
                )
            }
        };
        leases.expiring.insert(session, term);
        Ok(Some((command, Stamp::at(time))))
    }
    pub fn end_expiry(&self, session: u64, term: u64) {
        let mut leases = self.0.lock();
        if leases.expiring.get(&session) == Some(&term) {
            leases.expiring.remove(&session);
        }
    }
    pub fn removed(&self, session: u64) {
        self.0.lock().reads.remove(&session);
    }
}

pub trait Sessions: Send + Sync {
    /// Check leader authority for session work that holds no rows. A storage
    /// transaction still needs its own admission through CommitLog::admit.
    fn admit_session(&self) -> Result<Box<dyn CommitPermit + '_>>;
    /// Hold a numbered participant until its local rows are released.
    fn retain_participant(&self, id: TransactionId) -> Result<ParticipantPin>;
    /// Reject retired numbers before a volatile stream can answer or execute.
    fn check_packet(&self, id: TransactionId, body: bool) -> Result<()>;
    fn limits(&self) -> Result<Limits>;
    fn configure(&self, limits: Limits) -> Result<()>;
    fn open(&self, kind: Kind) -> Result<SessionKey>;
    /// Drop a session with all its results. Busy while a transaction in it
    /// runs or has no final decision.
    fn close(&self, session: SessionKey) -> Result<()>;
    fn gateway_group(&self, session: SessionKey, number: u64) -> Result<u64>;
    fn touch(&self, session: SessionKey, number: u64) -> Result<()>;
    /// Whether the log says that this number never began, which is a final
    /// Abort. With `seal`, the caller knows that the number was issued and its
    /// body has ended: decide it now unless it is registered. Asking does not
    /// count as activity, and an idle session expires here too.
    fn never_began(&self, id: TransactionId, seal: bool) -> Result<bool>;
    /// The caller holds a transaction or gateway session permit for `term`.
    fn reserve(&self, id: TransactionId, ack: u64, kind: Kind, term: u64) -> Result<Reservation> {
        let pin = self.reserve_body(id, ack, kind, term)?;
        if pin.needs_prefix {
            self.ensure_sealable(&pin)?;
        }
        Ok(pin)
    }
    /// A body without an external result handoff can defer the prefix write
    /// until its first mutation. A read alone will never need a Seal.
    fn reserve_body(
        &self,
        id: TransactionId,
        ack: u64,
        kind: Kind,
        term: u64,
    ) -> Result<Reservation>;
    /// Reserve a live client number without logging an Open, Expire or Touch.
    /// None permits a fresh, unnumbered read only. It cannot publish a write.
    fn reserve_read(
        &self,
        id: Option<TransactionId>,
        ack: u64,
        term: u64,
    ) -> Result<Option<Reservation>>;
    fn ensure_sealable(&self, pin: &Reservation) -> Result<()>;
    fn respond(
        &self,
        token: Token,
        receipt: GatewayReceipt,
        previous_group: u64,
        group: u64,
    ) -> Result<()>;
    fn expire_up_to(&self, limit: usize) -> Result<usize>;
    fn expire_idle(&self) -> Result<usize> {
        self.expire_up_to(usize::MAX)
    }
}
