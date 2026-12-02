//! Membership stays at the original endpoints and never opens replacement work.
use super::*;

pub struct RemoteConnections {
    network: Arc<dyn Transport>,
    peers: BTreeMap<u32, (String, ConnectionLeaseId)>,
    timeout: Duration,
}
impl Remotes {
    pub fn export_catalog_connections(
        &mut self, owners: &[u32], view: &crate::protocol::catalog_view::Descriptor,
    ) -> Result<RemoteConnections> {
        use crate::protocol::catalog_view::{Operation, Reply};
        if owners.is_empty() || owners != self.owners() {
            return Err(Error::new(ErrorCode::Invalid, "alias connection membership changed"));
        }
        let mut connections = RemoteConnections {
            network: self.network.clone(), peers: BTreeMap::new(), timeout: self.timeout,
        };
        for &owner in owners {
            let id = match self.call(owner, Action::CatalogView {
                owner, view: view.clone(), operation: Operation::ExportConnection,
            })? {
                Value::CatalogView { view: actual, reply: Reply::ConnectionExported(id) } if actual == *view => id,
                _ => return Err(Error::new(ErrorCode::Transport, "missing or mismatched alias connection export")),
            };
            if id.owner != owner || id.incarnation == 0 || id.serial == 0 {
                return Err(Error::new(ErrorCode::Transport, "invalid alias connection identity"));
            }
            connections.peers.insert(owner, (self.peers[&owner].endpoint.clone(), id));
        }
        Ok(connections)
    }

    pub fn exclude_catalog_alias_connections(
        &mut self, owners: &[u32], view: &crate::protocol::catalog_view::Descriptor,
        sources: Option<&BTreeMap<u32, ConnectionLeaseId>>,
    ) -> Result<crate::protocol::reader_exclusion::Admission> {
        use crate::protocol::{catalog_view::{Operation, Reply}, reader_exclusion::Admission};
        if owners.is_empty() || owners != self.owners()
            || sources.is_some_and(|sources| sources.keys().copied().collect::<Vec<_>>() != owners
                || sources.iter().any(|(&owner, id)| id.owner != owner || id.incarnation == 0 || id.serial == 0))
        {
            return Err(Error::new(ErrorCode::Invalid, "alias connection exclusion membership or source changed"));
        }
        let mut admission = Admission::Granted;
        for &owner in owners {
            let reply = match self.call(owner, Action::CatalogView {
                owner, view: view.clone(), operation: Operation::ExcludeConnections {
                    source: sources.and_then(|sources| sources.get(&owner)).copied(),
                },
            })? {
                Value::CatalogView { view: actual, reply: Reply::ConnectionExclusion(reply) } if actual == *view => reply,
                _ => return Err(Error::new(ErrorCode::Transport, "missing or mismatched alias connection exclusion reply")),
            };
            match reply {
                Admission::Capacity => admission = Admission::Capacity,
                Admission::Pending if admission != Admission::Capacity => admission = Admission::Pending,
                _ => (),
            }
        }
        Ok(admission)
    }
    /// Ask every original owner, retaining partial exclusion on a typed refusal.
    /// The native caller supplies live Reserved ownership and preserves this
    /// transaction on Pending/Capacity. Errors require original-ID cleanup.
    pub fn exclude_connections(
        &mut self,
        owners: &[u32],
        scope: &crate::protocol::write_reservations::Scope,
        sources: Option<&BTreeMap<u32, ConnectionLeaseId>>,
    ) -> Result<crate::protocol::reader_exclusion::Admission> {
        use crate::protocol::reader_exclusion::Admission;
        if owners.is_empty()
            || owners != self.owners()
            || sources.is_some_and(|sources| {
                sources.keys().copied().collect::<Vec<_>>() != owners
                    || sources.iter().any(|(&owner, id)| {
                        id.owner != owner || id.incarnation == 0 || id.serial == 0
                    })
            })
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "connection exclusion membership or source changed",
            ));
        }
        let mut admission = Admission::Granted;
        for &owner in owners {
            let Value::ConnectionExclusion(reply) = self.call(
                owner,
                Action::ExcludeConnections {
                    owner,
                    scope: scope.clone(),
                    source: sources.and_then(|sources| sources.get(&owner)).copied(),
                },
            )?
            else {
                return Err(Error::new(
                    ErrorCode::Transport,
                    "missing connection exclusion reply",
                ));
            };
            match reply {
                Admission::Capacity => admission = Admission::Capacity,
                Admission::Pending if admission != Admission::Capacity => {
                    admission = Admission::Pending
                }
                _ => (),
            }
        }
        Ok(admission)
    }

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
    /// Original completed membership identities, never replacement owners.
    pub fn source_leases(&self, owners: &[u32]) -> Result<BTreeMap<u32, ConnectionLeaseId>> {
        if owners.is_empty() || self.peers.keys().copied().collect::<Vec<_>>() != owners {
            return Err(Error::new(
                ErrorCode::Invalid,
                "connection source membership changed",
            ));
        }
        Ok(self
            .peers
            .iter()
            .map(|(&owner, (_, id))| (owner, *id))
            .collect())
    }

    pub fn all(&self, action: ConnectionLeaseAction, deadline: Instant) -> Result<()> {
        if self.visit_all(action, deadline)? { Ok(()) } else {
            Err(Error::new(ErrorCode::Transport, "connection maintenance deadline"))
        }
    }
    /// Return false when background scheduling leaves members unvisited. An
    /// actual transport, identity or lease error is still returned unchanged.
    pub fn renew_with_budget(&self, deadline: Instant) -> Result<bool> {
        self.visit_all(ConnectionLeaseAction::Renew, deadline)
    }
    fn visit_all(&self, action: ConnectionLeaseAction, deadline: Instant) -> Result<bool> {
        maintenance::visit(self.peers.values(), deadline, Instant::now, |(endpoint, id), timeout| {
            self
                .network
                .call(
                    endpoint,
                    Message::ConnectionLease(ConnectionLeaseRequest { id: *id, action }),
                    timeout.min(self.timeout),
                )
                .and_then(|reply| match reply {
                    Reply::ConnectionLease(reply) if reply.id == *id => reply.result,
                    Reply::Error(error) => Err(error),
                    _ => Err(Error::new(
                        ErrorCode::Transport,
                        "connection reply identity mismatch",
                    )),
                })
        })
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
