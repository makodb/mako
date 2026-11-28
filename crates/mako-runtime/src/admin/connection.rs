use super::{profiles::Profile, Failure};
use crate::{
    manager,
    wire::{self, ErrorCode, Message, Reply},
};
use serde::de::DeserializeOwned;
use std::time::{Duration, Instant};
use sto_core::protocol::contracts::Transport;

pub struct Client<'a> {
    pub profile: &'a Profile,
    pub transport: &'a dyn Transport,
    pub deadline: Instant,
}
impl<'a> Client<'a> {
    pub fn new(profile: &'a Profile, transport: &'a dyn Transport) -> Self {
        Self {
            profile,
            transport,
            deadline: Instant::now() + profile.timeout(),
        }
    }
    pub fn remaining(&self) -> Result<Duration, Failure> {
        if super::interrupted() {
            return Err(Failure::new(
                130,
                "interrupted",
                "interrupted; any submitted request may still finish",
            ));
        }
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            Err(Failure::new(3, "deadline", "command deadline elapsed"))
        } else {
            Ok(remaining)
        }
    }
    pub fn pause(&self) -> Result<(), Failure> {
        std::thread::sleep(self.remaining()?.min(Duration::from_millis(100)));
        Ok(())
    }
    pub fn direct(&self, endpoint: &str, message: Message) -> Result<Reply, Failure> {
        self.transport
            .call(
                endpoint,
                message,
                self.remaining()?.min(Duration::from_secs(3)),
            )
            .map_err(Failure::from)
    }
    /// All retries use byte-identical requests. Mutations with lost replies stay
    /// uncertain unless a successful durable reply resolves that exact request.
    pub fn call(
        &self,
        operation: u32,
        payload: Vec<u8>,
        mutation: bool,
    ) -> Result<Vec<u8>, Failure> {
        let message = Message::Manager {
            cluster: self.profile.cluster.clone(),
            operation,
            payload,
        };
        // Encode before transport: an invalid local request cannot have effects.
        wire::encode(&message).map_err(|e| Failure::usage(e.to_string()))?;
        let mut uncertain = false;
        let mut last = "manager unavailable".to_string();
        loop {
            for endpoint in &self.profile.endpoints {
                let budget = match self.remaining() {
                    Ok(budget) => budget,
                    Err(error) => {
                        return Err(if uncertain {
                            Failure::unknown(last)
                        } else {
                            error
                        })
                    }
                };
                let response = self.transport.call(
                    endpoint,
                    message.clone(),
                    budget.min(Duration::from_secs(3)),
                );
                match response {
                    Ok(Reply::Migration { status: 0, payload }) => return Ok(payload),
                    Ok(Reply::Migration { status, .. }) => {
                        use mako_sharding::types::Status;
                        match mako_sharding::wire::status(status) {
                            Status::Retry | Status::Busy => {
                                last = "manager is not authoritative or is busy".into()
                            }
                            Status::Io => {
                                uncertain |= mutation;
                                last = "manager persistence outcome unavailable".into();
                            }
                            value => {
                                let error = Failure::new(
                                    4,
                                    "rejected",
                                    format!("manager rejected request: {value:?}"),
                                );
                                return Err(if uncertain {
                                    Failure::unknown(error.message)
                                } else {
                                    error
                                });
                            }
                        }
                    }
                    Ok(Reply::Error(error)) => match error.code {
                        ErrorCode::Busy | ErrorCode::RouteChanged => {
                            // A CAS conflict is an explicit rejection, never an invitation to rebase.
                            if error.code == ErrorCode::RouteChanged {
                                return Err(if uncertain {
                                    Failure::unknown(error.to_string())
                                } else {
                                    Failure::from(error)
                                });
                            }
                            last = error.to_string();
                        }
                        ErrorCode::Transport | ErrorCode::Unknown | ErrorCode::CommittedFailure => {
                            uncertain |= mutation;
                            last = error.to_string();
                        }
                        _ => {
                            return Err(if uncertain {
                                Failure::unknown(error.to_string())
                            } else {
                                Failure::from(error)
                            })
                        }
                    },
                    Err(error) => {
                        uncertain |= mutation;
                        last = error.to_string();
                    }
                    Ok(_) => {
                        let message = "unexpected manager reply";
                        return Err(if mutation {
                            Failure::unknown(message)
                        } else {
                            Failure::new(3, "protocol", message)
                        });
                    }
                }
            }
            if let Err(error) = self.pause() {
                return Err(if uncertain {
                    Failure::unknown(last)
                } else {
                    error.with_message(last)
                });
            }
        }
    }
    pub fn read<T: DeserializeOwned>(
        &self,
        operation: u32,
        payload: Vec<u8>,
    ) -> Result<T, Failure> {
        wire::decode(&self.call(operation, payload, false)?).map_err(Failure::from)
    }
    pub fn registry(&self) -> Result<manager::registry::Registry, Failure> {
        self.read(manager::registry::REGISTRY, Vec::new())
    }
    pub fn manifest(&self) -> Result<manager::Manifest, Failure> {
        self.read(manager::DISCOVER, Vec::new())
    }
    pub fn replicas(&self, owner: u32) -> Result<crate::replication::Report, Failure> {
        self.read(manager::registry::REPLICATION, wire::encode(&owner)?)
    }
}

/// DNS work never submits RPCs. Resolution has the same budget as the call, and
/// an unfinished lookup is retained rather than spawning a new thread on retry.
pub struct Network {
    network: crate::rpc::Network,
    resolutions: parking_lot::Mutex<std::collections::HashMap<String, Resolution>>,
}
struct Resolution {
    started: Instant,
    receive: std::sync::mpsc::Receiver<Result<Vec<String>, String>>,
    result: Option<Result<Vec<String>, String>>,
}
impl Default for Network {
    fn default() -> Self {
        Self {
            network: crate::rpc::Network::default(),
            resolutions: parking_lot::Mutex::new(std::collections::HashMap::new()),
        }
    }
}
impl Transport for Network {
    fn call(&self, endpoint: &str, message: Message, timeout: Duration) -> wire::Result<Reply> {
        use std::net::ToSocketAddrs;
        let deadline = Instant::now() + timeout;
        let addresses = if endpoint.parse::<std::net::SocketAddrV4>().is_ok() {
            vec![endpoint.to_string()]
        } else {
            let mut cache = self.resolutions.lock();
            if cache.get(endpoint).is_some_and(|r| {
                r.result.is_some() && r.started.elapsed() > Duration::from_secs(60)
            }) {
                cache.remove(endpoint);
            }
            if !cache.contains_key(endpoint) {
                if cache.len() >= 256 {
                    return Err(wire::Error::new(
                        ErrorCode::Capacity,
                        "too many DNS names in this CLI session",
                    ));
                }
                let (send, receive) = std::sync::mpsc::sync_channel(1);
                let name = endpoint.to_string();
                std::thread::Builder::new()
                    .name("admin-dns".into())
                    .spawn(move || {
                        let result = name
                            .to_socket_addrs()
                            .map(|addresses| {
                                addresses
                                    .filter(|a| a.is_ipv4())
                                    .map(|a| a.to_string())
                                    .collect::<Vec<_>>()
                            })
                            .map_err(|e| e.to_string());
                        let _ = send.send(result);
                    })
                    .map_err(|e| wire::Error::new(ErrorCode::Transport, e.to_string()))?;
                cache.insert(
                    endpoint.to_string(),
                    Resolution {
                        started: Instant::now(),
                        receive,
                        result: None,
                    },
                );
            }
            let resolution = cache.get_mut(endpoint).expect("inserted DNS lookup");
            if resolution.result.is_none() {
                resolution.result = Some(
                    resolution
                        .receive
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .map_err(|_| {
                            wire::Error::new(ErrorCode::Transport, "DNS deadline elapsed")
                        })?,
                );
            }
            resolution
                .result
                .as_ref()
                .expect("resolved")
                .clone()
                .map_err(|e| wire::Error::new(ErrorCode::Transport, e))?
        };
        if addresses.is_empty() {
            return Err(wire::Error::new(
                ErrorCode::Invalid,
                "SRPC requires an IPv4 endpoint; DNS returned no IPv4 address",
            ));
        }
        // Pin one resolved address for this attempt. A failed response must not
        // cause an implicit replay outside the admin client's nonce-aware loop.
        self.network.call(
            &addresses[0],
            message,
            deadline.saturating_duration_since(Instant::now()),
        )
    }
}
