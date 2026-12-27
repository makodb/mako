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
        let mut round = 0u32;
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
            let delay = retry_delay(round);
            round = round.saturating_add(1);
            let pause = self
                .remaining()
                .map(|remaining| std::thread::sleep(remaining.min(delay)));
            if let Err(error) = pause {
                return Err(if uncertain {
                    Failure::unknown(last)
                } else {
                    let message = format!("{}; last response: {last}", error.message);
                    error.with_message(message)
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
    network: Box<dyn Transport>,
    resolutions: parking_lot::Mutex<std::collections::HashMap<String, Resolution>>,
}
struct Resolution {
    started: Instant,
    receive: std::sync::mpsc::Receiver<Result<Vec<String>, String>>,
    result: Option<Result<Vec<String>, String>>,
    next: usize,
    used: Instant,
}
impl Default for Network {
    fn default() -> Self {
        Self {
            network: Box::new(crate::rpc::Network::bounded(256)),
            resolutions: parking_lot::Mutex::new(std::collections::HashMap::new()),
        }
    }
}
impl Transport for Network {
    fn call(&self, endpoint: &str, message: Message, timeout: Duration) -> wire::Result<Reply> {
        use std::net::ToSocketAddrs;
        let deadline = Instant::now() + timeout;
        let address = if endpoint.parse::<std::net::SocketAddrV4>().is_ok() {
            endpoint.to_string()
        } else {
            let mut cache = self.resolutions.lock();
            if cache.get(endpoint).is_some_and(|r| {
                r.result.as_ref().is_some_and(|result| {
                    r.started.elapsed() > Duration::from_secs(if result.is_ok() { 60 } else { 5 })
                })
            }) {
                cache.remove(endpoint);
            }
            if !cache.contains_key(endpoint) {
                if cache.len() >= 256 {
                    let oldest = cache
                        .iter()
                        .filter(|(_, r)| r.result.is_some())
                        .min_by_key(|(_, r)| r.used)
                        .map(|(name, _)| name.clone());
                    if let Some(name) = oldest {
                        cache.remove(&name);
                    }
                }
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
                        next: 0,
                        used: Instant::now(),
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
            resolution.used = Instant::now();
            let addresses = resolution
                .result
                .as_ref()
                .expect("resolved")
                .as_ref()
                .map_err(|e| wire::Error::new(ErrorCode::Transport, e.clone()))?;
            if addresses.is_empty() {
                return Err(wire::Error::new(
                    ErrorCode::Invalid,
                    "SRPC requires an IPv4 endpoint; DNS returned no IPv4 address",
                ));
            }
            let address = addresses[resolution.next % addresses.len()].clone();
            resolution.next = resolution.next.wrapping_add(1);
            address
        };
        // Pin one resolved address for this attempt. A failed response must not
        // cause an implicit replay outside the admin client's nonce-aware loop.
        self.network.call(
            &address,
            message,
            deadline.saturating_duration_since(Instant::now()),
        )
    }
}

fn retry_delay(round: u32) -> Duration {
    let base = 50u64 << round.min(4);
    let jitter = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos() as u64
        ^ u64::from(std::process::id());
    Duration::from_millis(base + jitter % (base / 4 + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    #[test]
    fn hostname_retry_rotates_addresses_without_changing_the_request() {
        type Requests = Vec<(String, Vec<u8>)>;
        struct Addresses(Arc<Mutex<Requests>>);
        impl Transport for Addresses {
            fn call(&self, address: &str, request: Message, _: Duration) -> wire::Result<Reply> {
                self.0
                    .lock()
                    .unwrap()
                    .push((address.into(), wire::encode(&request)?));
                if address == "127.0.0.1:1" {
                    return Err(wire::Error::new(
                        ErrorCode::Transport,
                        "first address unavailable",
                    ));
                }
                Ok(Reply::Migration {
                    status: 0,
                    payload: vec![42],
                })
            }
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (_, receive) = std::sync::mpsc::channel();
        let mut resolutions = std::collections::HashMap::new();
        resolutions.insert(
            "manager.example:7000".to_string(),
            Resolution {
                started: Instant::now(),
                used: Instant::now(),
                receive,
                result: Some(Ok(vec!["127.0.0.1:1".into(), "127.0.0.1:2".into()])),
                next: 0,
            },
        );
        let network = Network {
            network: Box::new(Addresses(seen.clone())),
            resolutions: parking_lot::Mutex::new(resolutions),
        };
        let profile = Profile {
            cluster: "test".into(),
            endpoints: vec!["manager.example:7000".into()],
            timeout_ms: 1000,
            format: super::super::args::Format::Json,
        };
        assert_eq!(
            Client::new(&profile, &network)
                .call(manager::registry::CHANGE, vec![1, 2, 3], true)
                .unwrap(),
            vec![42]
        );
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_ne!(seen[0].0, seen[1].0);
        assert_eq!(seen[0].1, seen[1].1);
    }
}
