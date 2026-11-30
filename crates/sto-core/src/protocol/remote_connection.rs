//! Membership stays at the original endpoints and never opens replacement work.
use super::*;

pub struct RemoteConnections {
    network: Arc<dyn Transport>,
    peers: BTreeMap<u32, (String, ConnectionLeaseId)>,
    timeout: Duration,
}
impl Remotes {
    pub fn export_connections(&mut self, owners: &[u32]) -> Result<RemoteConnections> {
        if owners.is_empty() || owners != self.owners() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "connection membership changed",
            ));
        }
        let mut connections = RemoteConnections {
            network: self.network.clone(),
            peers: BTreeMap::new(),
            timeout: self.timeout,
        };
        for &owner in owners {
            let Value::ConnectionLease(id) =
                self.call(owner, Action::ExportConnectionLease { owner })?
            else {
                return Err(Error::new(ErrorCode::Transport, "missing connection lease"));
            };
            if id.owner != owner || id.incarnation == 0 || id.serial == 0 {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "invalid connection identity",
                ));
            }
            connections
                .peers
                .insert(owner, (self.peers[&owner].endpoint.clone(), id));
        }
        Ok(connections)
    }
}
impl RemoteConnections {
    pub fn all(&self, action: ConnectionLeaseAction, deadline: Instant) -> Result<()> {
        let mut failure = None;
        for (index, (endpoint, id)) in self.peers.values().enumerate() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(failure.unwrap_or_else(|| {
                    Error::new(ErrorCode::Transport, "connection maintenance deadline")
                }));
            }
            let timeout = (remaining / (self.peers.len() - index) as u32).min(self.timeout);
            let result = self
                .network
                .call(
                    endpoint,
                    Message::ConnectionLease(ConnectionLeaseRequest { id: *id, action }),
                    timeout,
                )
                .and_then(|reply| match reply {
                    Reply::ConnectionLease(reply) if reply.id == *id => reply.result,
                    Reply::Error(error) => Err(error),
                    _ => Err(Error::new(
                        ErrorCode::Transport,
                        "connection reply identity mismatch",
                    )),
                });
            if let Err(error) = result {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }
}
impl Drop for RemoteConnections {
    fn drop(&mut self) {
        // An uncertain registration or close remains bounded by the server's
        // finite lease. Cleanup does not release prepared transaction ownership.
        let _ = self.all(
            ConnectionLeaseAction::Close,
            Instant::now() + Duration::from_secs(1),
        );
    }
}
