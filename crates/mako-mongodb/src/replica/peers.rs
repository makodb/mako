//! A development replica group has a fixed mapping from MongoDB member
//! numbers to client and Mako Raft listeners. Raft traffic is loopback-only.
use crate::storage::Store;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub(crate) struct Peers {
    pub(super) local: u16,
    pub(super) hosts: Vec<String>,
    endpoints: Vec<String>,
    bootstrap: Option<u64>,
}

fn endpoint(s: &str) -> Result<SocketAddr, String> {
    s.parse::<SocketAddr>()
        .ok()
        .filter(|a| a.is_ipv4() && a.ip().is_loopback() && a.port() != 0)
        .ok_or_else(|| format!("Mako Raft needs a fixed IPv4 loopback address and port, got {s}"))
}

impl Peers {
    // Keep the advertised client hostname in the configuration and
    // manifest. Map only the literal localhost name to the IPv4 listener.
    // Raft transport addresses still require numeric loopback addresses.
    fn client_endpoint(host: &str) -> Result<SocketAddr, String> {
        match host.strip_prefix("localhost:") {
            Some(port) => endpoint(&format!("127.0.0.1:{port}")),
            None => endpoint(host),
        }
    }

    pub(super) fn client_address(&self, id: u16) -> Option<SocketAddr> {
        Self::client_endpoint(self.hosts.get(usize::from(id))?).ok()
    }

    /// The fixed Raft configuration uses the same index for a member's
    /// MongoDB ID and its client endpoint. Leaders have no upstream.
    pub(super) fn upstream(&self, node: u16, leader: Option<u16>) -> Option<(&str, i32)> {
        let id = leader.filter(|&id| id != node)?;
        let host = self.hosts.get(usize::from(id))?;
        Some((host.as_str(), i32::from(id)))
    }

    pub(super) fn report_bootstrap(&self) -> bool {
        self.bootstrap.is_some()
            && std::env::var("MAKO_MONGODB_REPORT_RAFT_LEADER").as_deref() == Ok("1")
    }

    pub(crate) fn parse(value: &str, bind: &str, bootstrap: Option<u64>) -> Result<Self, String> {
        let me = endpoint(bind)?;
        let mut hosts = Vec::new();
        let mut endpoints = Vec::new();
        let mut seen = BTreeSet::new();
        let mut local = None;
        for item in value.split(',') {
            let (mongo, raft) = item
                .split_once('@')
                .ok_or("--makoRaftPeers requires comma-separated CLIENT@RAFT addresses")?;
            let address = Self::client_endpoint(mongo)?;
            let raft = endpoint(raft)?;
            if !seen.insert(address) || !seen.insert(raft) {
                return Err("every Raft and MongoDB listener needs a distinct address".into());
            }
            if me == address {
                local = Some(hosts.len());
            }
            hosts.push(if mongo.starts_with("localhost:") {
                format!("localhost:{}", address.port())
            } else {
                address.to_string()
            });
            endpoints.push(raft.to_string());
        }
        if !(2..=7).contains(&hosts.len()) {
            return Err("--makoRaftPeers requires two to seven voting members".into());
        }
        let local =
            local.ok_or("--bind must match one of the client addresses in --makoRaftPeers")? as u16;
        Ok(Self {
            local,
            hosts,
            endpoints,
            bootstrap,
        })
    }

    fn identity(&self, path: &Path, name: &str) -> io::Result<u64> {
        let manifest = path.join("MAKO_REPLICA");
        let mut members = format!("mako-mongodb/1\n{name}\n");
        for (host, raft) in self.hosts.iter().zip(&self.endpoints) {
            members.push_str(&format!("{host}@{raft}\n"));
        }
        let identity = format!("{}\n{members}", self.local);
        let number = match self.bootstrap {
            Some(number) => {
                fs::create_dir_all(path)?;
                if fs::read_dir(path)?.next().transpose()?.is_some() {
                    return Err(io::Error::other(
                        "--makoRaftBootstrap requires an empty dbpath",
                    ));
                }
                let mut file = fs::File::create_new(&manifest)?;
                writeln!(file, "{number}\n{identity}")?;
                file.sync_all()?;
                fs::File::open(path)?.sync_all()?;
                number
            }
            None => {
                let saved = fs::read_to_string(manifest)?;
                let (number, config) = saved
                    .split_once('\n')
                    .ok_or_else(|| io::Error::other("missing replica identity"))?;
                if config != format!("{identity}\n") {
                    return Err(io::Error::other(
                        "replica set name, member or peer mapping changed",
                    ));
                }
                number
                    .parse()
                    .ok()
                    .filter(|v: &u64| *v != 0)
                    .ok_or_else(|| io::Error::other("invalid persisted Raft group number"))?
            }
        };
        // An inconsistent mapping cannot form a quorum, even if two sets use
        // the same group number or a port was recycled.
        let hash = Sha256::digest(format!("{number}\n{members}"));
        Ok(u64::from_be_bytes(hash[..8].try_into().unwrap()))
    }

    pub(crate) fn open(
        &self,
        path: &Path,
        name: &str,
        promotion: raft_host::PromotionLimits,
    ) -> Result<Arc<Store>, Box<dyn std::error::Error>> {
        let group = self.identity(path, name)?;
        let config = raft_host::Config {
            group,
            promotion,
            node: self.local,
            peers: self
                .endpoints
                .iter()
                .enumerate()
                .map(|(id, endpoint)| raft_host::Peer {
                    id: id as u16,
                    address: endpoint.clone(),
                    endpoint: String::new(),
                })
                .collect(),
            listen: self.endpoints[self.local as usize].clone(),
            directory: path.join("raft"),
            create: self.bootstrap.is_some(),
            election_timeout: Duration::from_millis(1500),
            heartbeat_interval: Duration::from_millis(50),
            rpc_timeout: Duration::from_millis(600),
            max_command_bytes: raft_host::MAX_COMMAND_BYTES,
            ..raft_host::Config::default()
        };
        Ok(Store::open_group(path, config)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_source_uses_the_leaders_member_id_and_client_endpoint() {
        let pairs = "localhost:2001@127.0.0.1:3001,localhost:2002@127.0.0.1:3002,localhost:2003@127.0.0.1:3003";
        let peers = Peers::parse(pairs, "127.0.0.1:2002", Some(44)).unwrap();
        assert_eq!(peers.upstream(1, Some(0)), Some(("localhost:2001", 0)));
        assert_eq!(peers.upstream(1, Some(2)), Some(("localhost:2003", 2)));
        assert_eq!(peers.upstream(2, Some(1)), Some(("localhost:2002", 1)));
        assert_eq!(peers.upstream(1, Some(1)), None);
        assert_eq!(peers.upstream(1, None), None);
        assert_eq!(peers.upstream(1, Some(3)), None);
    }

    #[test]
    fn voter_client_hostnames_keep_loopback_identity_and_distinct_ports() {
        let mapping = "localhost:2001@127.0.0.1:3001,localhost:2002@127.0.0.1:3002";
        let bind = "127.0.0.1:2002";
        let peers = Peers::parse(mapping, bind, Some(44)).unwrap();
        assert_eq!(peers.local, 1);
        assert_eq!(peers.hosts, ["localhost:2001", "localhost:2002"]);
        assert_eq!(peers.client_address(1), Some(bind.parse().unwrap()));
        for invalid in [
            mapping.replace("localhost:2001", "127.0.0.1:2002"),
            mapping.replace("localhost:2001", "localhost:3002"),
            mapping.replace("localhost:2001", "localhost:0"),
            mapping.replace("localhost:2001", "other:2001"),
            mapping.replace("127.0.0.1:3001", "localhost:3001"),
        ] {
            assert!(Peers::parse(&invalid, bind, Some(44)).is_err());
        }
    }

    #[test]
    fn identity_pins_local_node_cluster_and_ordered_endpoints() {
        let members = "127.0.0.1:2001@127.0.0.1:3001,127.0.0.1:2002@127.0.0.1:3002";
        let a = "127.0.0.1:2001";
        let b = "127.0.0.1:2002";
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let peers = Peers::parse(members, a, Some(31)).unwrap();
        let id = peers.identity(path, "rs").unwrap();
        assert!(peers.identity(path, "rs").is_err());
        let peers = Peers::parse(members, a, None).unwrap();
        assert_eq!(id, peers.identity(path, "rs").unwrap());
        assert!(peers.identity(path, "other").is_err());
        assert!(Peers::parse(members, b, None)
            .unwrap()
            .identity(path, "rs")
            .is_err());
        assert!(Store::open(path).is_err());
        let other = tempfile::tempdir().unwrap();
        assert_eq!(
            Peers::parse(members, b, Some(31))
                .unwrap()
                .identity(other.path(), "rs")
                .unwrap(),
            id
        );
        for invalid in [
            "",
            "invalid",
            &members.replace("3001", "2002"),
            &members.replace("3001", "0"),
            &members.replace("127.0.0.1:3002", "0.0.0.0:3002"),
        ] {
            assert!(Peers::parse(invalid, a, None).is_err());
        }
    }
}
