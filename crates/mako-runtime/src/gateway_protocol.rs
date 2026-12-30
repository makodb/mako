//! External Rust client using the existing verified pending-request sequencer.
//! It can be built without the native-storage feature or any Masstree library.
use sto_core::protocol::{contracts::Transport, wire::*};
use mako_sharding::{gateway as core, types::NO_SNAPSHOT};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use sto_core::protocol::sessions::{numbered, Limits, SessionKey};

/// Only for an unsaved read that can start over. A failed leader challenge
/// must remain retryable by existing clients. Never apply this to a pending
/// mutation or to an unconfirmed release on the caller's own stream.
pub(crate) fn read_error(error: Error) -> Error {
    match error.code {
        ErrorCode::Transport
        | ErrorCode::Closed
        | ErrorCode::RouteChanged
        | ErrorCode::Unknown
        | ErrorCode::CommittedFailure => {
            Error::new(ErrorCode::RouteChanged, "read interrupted, try again")
        }
        ErrorCode::Busy => Error::new(ErrorCode::Busy, "read busy, try again"),
        _ => error,
    }
}

pub(crate) fn read_reply(reply: Reply) -> Reply {
    match reply {
        Reply::Error(error) => Reply::Error(read_error(error)),
        Reply::Gateway(r) if r.outcome == core::IN_FLIGHT => {
            Reply::Error(Error::new(ErrorCode::Busy, "read in flight, try again"))
        }
        Reply::Gateway(r) if matches!(r.outcome, core::UNKNOWN | core::ABORTED) => Reply::Error(
            Error::new(ErrorCode::RouteChanged, "read interrupted, try again"),
        ),
        other => other,
    }
}

pub fn intent(request: &GatewayRequest) -> Result<core::Request> {
    if request.key.len() > 64 || request.value.len() > 8000 {
        return Err(Error::new(
            ErrorCode::Invalid,
            "gateway request exceeds byte bounds",
        ));
    }
    let mut result = core::Request {
        kind: request.kind,
        client: request.client,
        sequence: request.sequence,
        session: request.session,
        table: 0,
        ownership_version: 0,
        snapshot_version: NO_SNAPSHOT,
        owner: 0,
        physical_table: 0,
        route_known: false,
        fixed_coordinate: false,
        coordinate: Vec::new(),
        key: request.key.clone(),
        name: Vec::new(),
        value: request.value.clone(),
    };
    if let Some(target) = &request.target {
        result.table = target.access.table.table;
        result.owner = target.owner;
        result.physical_table = u32::from(target.log_id);
        result.route_known = true;
        result.fixed_coordinate = target.access.table.warehouse != 0;
        result.coordinate = if result.fixed_coordinate {
            target.access.table.warehouse.to_be_bytes().to_vec()
        } else {
            request.key.clone()
        };
        if let Some(route) = target.access.route {
            if route.owner != target.owner {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "inconsistent gateway route owner",
                ));
            }
            result.ownership_version = route.ownership_version;
            result.snapshot_version = route.snapshot_version;
        }
    }
    Ok(result)
}
fn request(prepared: &core::Request) -> Result<GatewayRequest> {
    let target =
        if prepared.route_known {
            let warehouse =
                if prepared.fixed_coordinate {
                    u32::from_be_bytes(prepared.coordinate.as_slice().try_into().map_err(|_| {
                        Error::new(ErrorCode::Invalid, "invalid warehouse coordinate")
                    })?)
                } else {
                    0
                };
            let route = if prepared.snapshot_version == NO_SNAPSHOT {
                None
            } else {
                Some(Route {
                    owner: prepared.owner,
                    ownership_version: prepared.ownership_version,
                    snapshot_version: prepared.snapshot_version,
                })
            };
            Some(Target {
                owner: prepared.owner,
                access: Access {
                    table: TableKey {
                        table: prepared.table,
                        warehouse,
                    },
                    route,
                },
                log_id: u16::try_from(prepared.physical_table)
                    .map_err(|_| Error::new(ErrorCode::Invalid, "invalid physical table ID"))?,
            })
        } else {
            None
        };
    Ok(GatewayRequest {
        client: prepared.client,
        sequence: prepared.sequence,
        session: prepared.session,
        kind: prepared.kind,
        target,
        key: prepared.key.clone(),
        value: prepared.value.clone(),
        forwarded: false,
    })
}

#[derive(Clone, Copy)]
enum Connection {
    Open,
    Resume(u64),
    Numbered { resumed: bool },
    MultiOwner,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Delivery {
    Fresh,
    /// The caller has selected the session for the next operation.
    Selected,
    /// A copy may have been sent, possibly on another connection.
    Pending,
}

/// Setup, discovery and delivery share the call's start time. A standalone
/// read reserves the second half for rediscovery if its first delivery stalls.
struct Attempt {
    started: Instant,
    first_delivery: Option<Duration>,
    endpoint: Option<String>,
}

impl Attempt {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            first_delivery: None,
            endpoint: None,
        }
    }
}

pub struct GatewayClient {
    network: Arc<dyn Transport>,
    endpoint: String,
    replicas: Option<(u32, Mutex<ReplicaSet>)>,
    sequencer: core::Client,
    identity: SessionKey,
    connection: Connection,
    delivery: Delivery,
    /// The open BEGIN group, which a new session has to begin again.
    session: u64,
    regroup: bool,
    session_endpoint: Option<String>,
    timeout: Duration,
}
impl GatewayClient {
    /// Open lazily so the first operation can use replica discovery.
    pub fn connect(
        network: Arc<dyn Transport>,
        endpoint: String,
        timeout: Duration,
    ) -> Result<Self> {
        use std::io::Read;
        let mut nonce = [0; 8];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut file| file.read_exact(&mut nonce))
            .map_err(|e| Error::new(ErrorCode::Fatal, e.to_string()))?;
        let fallback = (u64::from_ne_bytes(nonce) & (u64::MAX >> 2)) | (1 << 63);
        let mut client = Self::with_identity(network, endpoint, fallback, 1, timeout)?;
        client.connection = Connection::Open;
        Ok(client)
    }
    /// Resume an issued identity. `first` is the next unacknowledged sequence.
    /// A numbered session needs its whole key, a legacy identity is just a number.
    pub fn with_identity(
        network: Arc<dyn Transport>,
        endpoint: String,
        client: impl Into<SessionKey>,
        first: u64,
        timeout: Duration,
    ) -> Result<Self> {
        if timeout.is_zero() {
            return Err(Error::new(ErrorCode::Invalid, "zero gateway deadline"));
        }
        if Instant::now().checked_add(timeout).is_none() {
            return Err(Error::new(ErrorCode::Invalid, "gateway deadline overflow"));
        }
        let client = client.into();
        let sequencer = core::Client::new(client.id, first)
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "invalid gateway client identity"))?;
        Ok(Self {
            network,
            endpoint,
            replicas: None,
            sequencer,
            identity: client,
            connection: if numbered(client.id) {
                Connection::Resume(first)
            } else {
                Connection::MultiOwner
            },
            // The first request may repeat one from an earlier connection.
            delivery: if numbered(client.id) {
                Delivery::Pending
            } else {
                Delivery::Fresh
            },
            session: 0,
            regroup: false,
            session_endpoint: None,
            timeout,
        })
    }
    /// Select the session for the next operation. Asking again after a pause
    /// refreshes an idle session if no request is pending. Use request_id to
    /// save the sequence as well, including after an implicit BEGIN.
    pub fn session_id(&mut self) -> Result<SessionKey> {
        self.select_session(&mut Attempt::new())
    }
    fn select_session(&mut self, attempt: &mut Attempt) -> Result<SessionKey> {
        // A resumed sequence may already have run on another connection.
        // Only a new, unbound request can start in a different session.
        if matches!(self.connection, Connection::Numbered { resumed: false })
            && self.delivery != Delivery::Pending
        {
            match self.open_session(Some((self.identity, u64::MAX)), attempt) {
                Err(e) if e.code == ErrorCode::SessionExpired => self.reset(),
                other => {
                    other?;
                }
            }
        }
        let key = self.connected(attempt)?;
        // Finish the hidden request before exposing the user's number. If its
        // reply is lost, the same BEGIN must be retried first.
        if self.regroup {
            let begun = self.request(core::BEGIN, None, &[], &[], attempt)?;
            terminal(&begun)?;
            self.regroup = false;
        }
        if self.delivery == Delivery::Fresh {
            self.delivery = Delivery::Selected;
        }
        Ok(key)
    }
    /// Save this pair with the exact operation before sending. Repeated calls
    /// return the selected or pending identity. Resume with `with_identity`.
    pub fn request_id(&mut self) -> Result<(SessionKey, u64)> {
        self.select_request(&mut Attempt::new())
    }
    fn select_request(&mut self, attempt: &mut Attempt) -> Result<(SessionKey, u64)> {
        if self.delivery != Delivery::Selected {
            self.select_session(attempt)?;
        }
        let sequence = self
            .sequencer
            .next_sequence()
            .ok_or_else(|| Error::new(ErrorCode::Capacity, "gateway sequence exhausted"))?;
        Ok((self.identity, sequence))
    }
    fn open_session(
        &self,
        resume: Option<(SessionKey, u64)>,
        attempt: &mut Attempt,
    ) -> Result<Option<GatewaySession>> {
        match self.call(Message::OpenSession(resume), attempt)? {
            Reply::Session(Ok(Some(opened)))
                if !numbered(opened.client.id)
                    || resume.is_some_and(|(key, _)| key != opened.client) =>
            {
                Err(Error::new(
                    ErrorCode::Transport,
                    "invalid session open reply",
                ))
            }
            Reply::Session(Ok(None)) if self.identity.token != [0; 2] => Err(Error::new(
                ErrorCode::Transport,
                "gateway cannot resume a numbered session",
            )),
            Reply::Session(opened) => opened,
            Reply::Error(e) => Err(e),
            _ => Err(Error::new(
                ErrorCode::Transport,
                "invalid session open reply",
            )),
        }
    }
    /// The next request opens a new session. Its numbers start again.
    fn reset(&mut self) {
        self.connection = Connection::Open;
        self.delivery = Delivery::Fresh;
        self.regroup |= self.session != 0;
        self.session = 0;
    }
    /// Give up the session and its saved results at once instead of when it
    /// expires. Refused while a request has no known result: repeat it first.
    /// Dropping the client only disconnects, so that it can be resumed.
    pub fn close(&mut self) -> Result<()> {
        if self.delivery == Delivery::Pending {
            return Err(Error::new(
                ErrorCode::Unknown,
                "a pending gateway request has no known result",
            ));
        }
        if matches!(self.connection, Connection::Numbered { .. }) {
            let message = Message::CloseSession(self.identity);
            match self.call(message, &mut Attempt::new())? {
                Reply::SessionClosed(Ok(())) => (),
                // Someone else removed it.
                Reply::SessionClosed(Err(e)) if e.code == ErrorCode::SessionExpired => (),
                Reply::SessionClosed(Err(e)) | Reply::Error(e) => return Err(e),
                _ => {
                    return Err(Error::new(
                        ErrorCode::Transport,
                        "invalid session close reply",
                    ))
                }
            }
            self.session = 0;
            self.reset();
        }
        Ok(())
    }
    fn connected(&mut self, attempt: &mut Attempt) -> Result<SessionKey> {
        let resume = match self.connection {
            Connection::Open => None,
            Connection::Resume(first) => Some((self.identity, first)),
            Connection::Numbered { .. } | Connection::MultiOwner => return Ok(self.identity),
        };
        match self.open_session(resume, attempt)? {
            Some(opened) => {
                if resume.is_none() {
                    self.sequencer =
                        core::Client::new(opened.client.id, 1).expect("valid gateway identity");
                    self.identity = opened.client;
                }
                self.session = opened.group;
                self.connection = Connection::Numbered {
                    resumed: resume.is_some(),
                };
            }
            None => {
                self.connection = Connection::MultiOwner;
                self.delivery = Delivery::Fresh;
            }
        }
        Ok(self.identity)
    }
    pub fn session_limits(&self) -> Result<Limits> {
        self.limits(None)
    }
    pub fn set_session_limits(&self, limits: Limits) -> Result<Limits> {
        self.limits(Some(limits))
    }
    fn limits(&self, limits: Option<Limits>) -> Result<Limits> {
        match self.call(Message::SessionLimits(limits), &mut Attempt::new())? {
            Reply::SessionLimits(result) => result,
            Reply::Error(e) => Err(e),
            _ => Err(Error::new(
                ErrorCode::Transport,
                "invalid session settings reply",
            )),
        }
    }
    pub fn resolve(&self, request: RouteRequest) -> Result<Target> {
        match self.call(Message::Route(request), &mut Attempt::new())? {
            Reply::Route(result) => result,
            Reply::Error(error) => Err(error),
            _ => Err(Error::new(
                ErrorCode::Transport,
                "unexpected route response",
            )),
        }
    }
    pub fn set_replicas(&mut self, owner: u32, mut replicas: ReplicaSet) -> Result<()> {
        replicas.normalize()?;
        self.replicas = Some((owner, Mutex::new(replicas)));
        Ok(())
    }
    fn remaining(&self, attempt: &Attempt) -> Result<Duration> {
        attempt
            .first_delivery
            .unwrap_or(self.timeout)
            .checked_sub(attempt.started.elapsed())
            .filter(|left| !left.is_zero())
            .ok_or_else(|| Error::new(ErrorCode::Transport, "gateway deadline elapsed"))
    }
    fn call(&self, message: Message, attempt: &mut Attempt) -> Result<Reply> {
        let endpoint = self.endpoint(attempt)?;
        self.network
            .call(&endpoint, message, self.remaining(attempt)?)
    }
    fn endpoint(&self, attempt: &mut Attempt) -> Result<String> {
        if let Some(endpoint) = &attempt.endpoint {
            return Ok(endpoint.clone());
        }
        let selected = if let Some((owner, directory)) = &self.replicas {
            let seeds = directory.lock().expect("replica directory").clone();
            let (leader, status) = sto_core::protocol::contracts::discover_leader(
                &*self.network,
                *owner,
                &seeds,
                self.remaining(attempt)?,
            )?;
            // Retain the confirmed directory across calls, never authority.
            // Groups without published transaction addresses keep their seeds.
            let mut current = ReplicaSet {
                group: seeds.group,
                endpoints: status.endpoints,
            };
            if current.normalize().is_ok() {
                if let Some(index) = current.endpoints.iter().position(|s| s == &leader) {
                    current.endpoints.swap(0, index);
                    *directory.lock().expect("replica directory") = current;
                }
            }
            leader
        } else {
            self.endpoint.clone()
        };
        if self
            .session_endpoint
            .as_ref()
            .is_some_and(|endpoint| *endpoint != selected)
        {
            return Err(Error::new(
                ErrorCode::Closed,
                "gateway session ended with its replica; create a new client",
            ));
        }
        attempt.endpoint = Some(selected.clone());
        Ok(selected)
    }
    /// Unresolved mutations retain the exact request. Calling again
    /// with the same intent resends that identity; a different intent is refused.
    /// An idle session can be replaced before a new request gets a number.
    /// After that, SessionExpired is final for this delivery. The caller
    /// decides whether to start a new operation.
    pub fn execute(
        &mut self,
        kind: u32,
        target: Option<Target>,
        key: &[u8],
        value: &[u8],
    ) -> Result<GatewayResponse> {
        let mut attempt = Attempt::new();
        if kind == core::GET
            && self.session == 0
            && !self.regroup
            && !self.sequencer.pending_effect()
        {
            attempt.first_delivery = Some((self.timeout / 2).max(Duration::from_nanos(1)));
        }
        let mut delay = Duration::from_millis(1);
        loop {
            let result = self
                .select_request(&mut attempt)
                .and_then(|_| self.request(kind, target.clone(), key, value, &mut attempt));
            let Err(error) = result else { return result };
            if error.code == ErrorCode::SessionExpired {
                self.reset();
                return Err(error);
            }
            // A different pending operation (including a hidden BEGIN)
            // still needs its exact reply. Never consume or retry it as a GET.
            if kind != core::GET || self.sequencer.pending_effect() || self.regroup {
                return Err(error);
            }
            let error = read_error(error);
            attempt.first_delivery = None;
            if self.session == 0
                && matches!(error.code, ErrorCode::RouteChanged | ErrorCode::Busy)
                && self.remaining(&attempt).is_ok_and(|left| left > delay)
            {
                std::thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_millis(25));
                // Keep the original request and deadline, rediscover authority.
                attempt.endpoint = None;
                continue;
            }
            if self.sequencer.abandon_read() {
                self.delivery = Delivery::Fresh;
            }
            return Err(error);
        }
    }
    fn request(
        &mut self,
        kind: u32,
        target: Option<Target>,
        key: &[u8],
        value: &[u8],
        attempt: &mut Attempt,
    ) -> Result<GatewayResponse> {
        let proposed = GatewayRequest {
            client: 0,
            sequence: 0,
            session: self.session,
            kind,
            target,
            key: key.to_vec(),
            value: value.to_vec(),
            forwarded: false,
        };
        let prepared = self
            .sequencer
            .prepare(intent(&proposed)?)
            .map_err(|_| {
                Error::new(
                    ErrorCode::Unknown,
                    "pending gateway request differs or sequence exhausted",
                )
            })?
            .clone();
        let numbered = matches!(self.connection, Connection::Numbered { .. });
        if numbered {
            self.delivery = Delivery::Pending;
        }
        let request = request(&prepared)?;
        let endpoint = self.endpoint(attempt)?;
        let message = if numbered {
            // This SDK keeps exactly one request pending. Pipelined callers
            // of the wire protocol supply their own contiguous prefix.
            Message::NumberedGateway {
                acknowledged: prepared.sequence - 1,
                token: self.identity.token,
                request,
            }
        } else {
            Message::Gateway(request)
        };
        let reply = self
            .network
            .call(&endpoint, message, self.remaining(attempt)?)?;
        let reply = if kind == core::GET {
            read_reply(reply)
        } else {
            reply
        };
        let reply = match reply {
            Reply::Gateway(reply) => reply,
            // A transport rejection can follow a previously committed
            // attempt. Keep its identity pending until the journal answers.
            Reply::Error(error) if numbered || kind == core::GET => return Err(error),
            Reply::Error(error)
                if matches!(
                    error.code,
                    ErrorCode::Busy | ErrorCode::Closed | ErrorCode::Invalid | ErrorCode::Capacity
                ) =>
            {
                GatewayResponse {
                    client: prepared.client,
                    sequence: prepared.sequence,
                    snapshot_version: prepared.snapshot_version,
                    status: if error.code == ErrorCode::Busy { 4 } else { 2 },
                    outcome: core::ABORTED,
                    op_result: false,
                    value: Vec::new(),
                }
            }
            Reply::Error(error) => return Err(error),
            _ => {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "unexpected gateway response",
                ))
            }
        };
        if reply.client != prepared.client
            || reply.sequence != prepared.sequence
            || reply.snapshot_version != prepared.snapshot_version
        {
            return Err(Error::new(
                ErrorCode::Transport,
                "gateway response identity mismatch",
            ));
        }
        if self.sequencer.complete(
            reply.client,
            reply.sequence,
            reply.snapshot_version,
            reply.outcome,
        ) {
            self.delivery = Delivery::Fresh;
        }
        if reply.outcome == core::COMMITTED {
            match kind {
                core::BEGIN => {
                    self.session = prepared.session;
                    // Numbered grouping state is in the replicated journal.
                    self.session_endpoint =
                        matches!(self.connection, Connection::MultiOwner).then_some(endpoint);
                }
                core::COMMIT | core::ROLLBACK => {
                    self.session = 0;
                    self.session_endpoint = None;
                }
                _ => (),
            }
        }
        Ok(reply)
    }
    pub fn get(&mut self, target: Target, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let reply = self.execute(core::GET, Some(target), key, &[])?;
        terminal(&reply)?;
        Ok(if reply.op_result {
            Some(reply.value)
        } else {
            None
        })
    }
    pub fn put(&mut self, target: Target, key: &[u8], value: &[u8]) -> Result<()> {
        let reply = self.execute(core::PUT, Some(target), key, value)?;
        terminal(&reply)
    }
    pub fn insert(&mut self, target: Target, key: &[u8], value: &[u8]) -> Result<bool> {
        let reply = self.execute(core::INSERT, Some(target), key, value)?;
        terminal(&reply)?;
        Ok(reply.op_result)
    }
    pub fn remove(&mut self, target: Target, key: &[u8]) -> Result<bool> {
        let reply = self.execute(core::DELETE, Some(target), key, &[])?;
        terminal(&reply)?;
        Ok(reply.op_result)
    }
    /// Session grouping matches the existing API: each operation auto-commits.
    pub fn begin_session(&mut self) -> Result<()> {
        let reply = self.execute(core::BEGIN, None, &[], &[])?;
        terminal(&reply)
    }
    pub fn end_session(&mut self, rollback: bool) -> Result<()> {
        let reply = self.execute(
            if rollback {
                core::ROLLBACK
            } else {
                core::COMMIT
            },
            None,
            &[],
            &[],
        )?;
        terminal(&reply)
    }
}
fn terminal(reply: &GatewayResponse) -> Result<()> {
    match reply.outcome {
        core::COMMITTED => Ok(()),
        core::UNKNOWN => Err(Error::new(
            ErrorCode::Unknown,
            "gateway outcome is unresolved",
        )),
        core::IN_FLIGHT => Err(Error::new(
            ErrorCode::Busy,
            "gateway request is still in flight",
        )),
        core::ABORTED => Err(Error::new(
            if reply.status == 4 {
                ErrorCode::Busy
            } else {
                ErrorCode::Conflict
            },
            "gateway operation aborted",
        )),
        _ => Err(Error::new(ErrorCode::Invalid, "gateway request rejected")),
    }
}
