//! External Rust client using the existing verified pending-request sequencer.
//! It can be built without the native-storage feature or any Masstree library.
use sto_core::protocol::{contracts::Transport, wire::*};
use mako_sharding::{gateway as core, types::NO_SNAPSHOT};
use std::{sync::Arc, time::Duration};
use sto_core::protocol::sessions::{numbered, Limits};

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
    Numbered,
    MultiOwner,
}

pub struct GatewayClient {
    network: Arc<dyn Transport>,
    endpoint: String,
    replicas: Option<(u32, ReplicaSet)>,
    sequencer: core::Client,
    identity: u64,
    connection: Connection,
    session: u64,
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
    pub fn with_identity(
        network: Arc<dyn Transport>,
        endpoint: String,
        client: u64,
        first: u64,
        timeout: Duration,
    ) -> Result<Self> {
        if timeout.is_zero() {
            return Err(Error::new(ErrorCode::Invalid, "zero gateway deadline"));
        }
        let sequencer = core::Client::new(client, first)
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "invalid gateway client identity"))?;
        Ok(Self {
            network,
            endpoint,
            replicas: None,
            sequencer,
            identity: client,
            connection: if numbered(client) {
                Connection::Resume(first)
            } else {
                Connection::MultiOwner
            },
            session: 0,
            session_endpoint: None,
            timeout,
        })
    }
    /// Save this ID with the pending sequence before sending a request whose
    /// reply must be recoverable through a new connection.
    pub fn session_id(&mut self) -> Result<u64> {
        let resume = match self.connection {
            Connection::Open => None,
            Connection::Resume(first) => Some((self.identity, first)),
            Connection::Numbered | Connection::MultiOwner => return Ok(self.identity),
        };
        match self.network.call(
            &self.endpoint()?,
            Message::OpenSession(resume),
            self.timeout,
        )? {
            Reply::Session(Ok(Some(opened)))
                if numbered(opened.client) && resume.is_none_or(|(id, _)| id == opened.client) =>
            {
                if resume.is_none() {
                    self.sequencer =
                        core::Client::new(opened.client, 1).expect("valid gateway identity");
                    self.identity = opened.client;
                }
                self.session = opened.group;
                self.connection = Connection::Numbered;
            }
            Reply::Session(Ok(None)) => self.connection = Connection::MultiOwner,
            Reply::Session(Err(e)) | Reply::Error(e) => return Err(e),
            _ => {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "invalid session open reply",
                ))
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
        match self.network.call(
            &self.endpoint()?,
            Message::SessionLimits(limits),
            self.timeout,
        )? {
            Reply::SessionLimits(result) => result,
            Reply::Error(e) => Err(e),
            _ => Err(Error::new(
                ErrorCode::Transport,
                "invalid session settings reply",
            )),
        }
    }
    pub fn resolve(&self, request: RouteRequest) -> Result<Target> {
        let endpoint = self.endpoint()?;
        match self
            .network
            .call(&endpoint, Message::Route(request), self.timeout)?
        {
            Reply::Route(result) => result,
            Reply::Error(error) => Err(error),
            _ => Err(Error::new(
                ErrorCode::Transport,
                "unexpected route response",
            )),
        }
    }
    pub fn set_replicas(&mut self, owner: u32, replicas: ReplicaSet) -> Result<()> {
        if replicas.endpoints.is_empty() {
            return Err(Error::new(ErrorCode::Invalid, "empty replica group"));
        }
        self.replicas = Some((owner, replicas));
        Ok(())
    }
    fn endpoint(&self) -> Result<String> {
        let selected = match &self.replicas {
            Some((owner, replicas)) => self.network.find_leader(*owner, replicas, self.timeout),
            None => Ok(self.endpoint.clone()),
        }?;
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
        Ok(selected)
    }
    /// Unknown and in-flight responses retain the exact request. Calling again
    /// with the same intent resends that identity; a different intent is refused.
    pub fn execute(
        &mut self,
        kind: u32,
        target: Option<Target>,
        key: &[u8],
        value: &[u8],
    ) -> Result<GatewayResponse> {
        self.session_id()?;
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
        let request = request(&prepared)?;
        let endpoint = self.endpoint()?;
        let message = if matches!(self.connection, Connection::Numbered) {
            // This SDK keeps exactly one request pending. Pipelined callers
            // of the wire protocol supply their own contiguous prefix.
            Message::NumberedGateway {
                acknowledged: prepared.sequence - 1,
                request,
            }
        } else {
            Message::Gateway(request)
        };
        let reply = match self.network.call(&endpoint, message, self.timeout)? {
            Reply::Gateway(reply) => reply,
            // A transport rejection can follow a previously committed
            // attempt. Keep its identity pending until the journal answers.
            Reply::Error(error) if matches!(self.connection, Connection::Numbered) => {
                return Err(error)
            }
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
        self.sequencer.complete(
            reply.client,
            reply.sequence,
            reply.snapshot_version,
            reply.outcome,
        );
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
