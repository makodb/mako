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
    pub(crate) fn parse(value: &str, bind: &str, bootstrap: Option<u64>) -> Result<Self, String> {
        let me = endpoint(bind)?;
        let mut hosts = Vec::new();
        let mut endpoints = Vec::new();
        let mut seen = BTreeSet::new();
        for item in value.split(',') {
            let (mongo, raft) = item
                .split_once('@')
                .ok_or("--makoRaftPeers requires comma-separated CLIENT@RAFT addresses")?;
            let mongo = endpoint(mongo)?;
            let raft = endpoint(raft)?;
            if !seen.insert(mongo) || !seen.insert(raft) {
                return Err("every Raft and MongoDB listener needs a distinct address".into());
            }
            hosts.push(mongo.to_string());
            endpoints.push(raft.to_string());
        }
        if !(2..=7).contains(&hosts.len()) {
            return Err("--makoRaftPeers requires two to seven voting members".into());
        }
        let local = hosts
            .iter()
            .position(|s| s == &me.to_string())
            .ok_or("--bind must match one of the client addresses in --makoRaftPeers")?
            as u16;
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
    ) -> Result<Arc<Store>, Box<dyn std::error::Error>> {
        let group = self.identity(path, name)?;
        let config = raft_host::Config {
            group,
            node: self.local,
            peers: self
                .endpoints
                .iter()
                .enumerate()
                .map(|(id, endpoint)| raft_host::Peer {
                    id: id as u16,
                    address: endpoint.clone(),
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
