//! Native JSON/YAML configuration. Application validation happens before any
//! listener, database directory or worker is created.
use crate::{node::Config, wire::*};
use serde::de::DeserializeOwned;
use std::{collections::BTreeSet, io::Read, path::Path};

const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
pub fn read<T: DeserializeOwned>(path: impl AsRef<Path>) -> Result<T> {
    let path = path.as_ref();
    let file = std::fs::File::open(path)
        .map_err(|error| invalid(format!("{}: {error}", path.display())))?;
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| invalid(error.to_string()))?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(invalid("configuration exceeds 4 MiB"));
    }
    if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        serde_json::from_slice(&bytes)
            .map_err(|error| invalid(format!("{}: {error}", path.display())))
    } else {
        serde_saphyr::from_slice(&bytes)
            .map_err(|error| invalid(format!("{}: {error}", path.display())))
    }
}
fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorCode::Invalid, message)
}

/// Compare only advertised addresses. A listener may deliberately bind a
/// different local interface or port.
pub(crate) fn normalize_voters(peers: &mut [crate::node::ReplicaPeer]) -> Result<()> {
    use crate::rpc::advertised;
    if peers.is_empty() || peers.len() > 256 {
        return Err(invalid("Raft needs 1 to 256 initial voters"));
    }
    let transactions = !peers[0].endpoint.is_empty();
    let mut ids = BTreeSet::new();
    let mut addresses = BTreeSet::new();
    for peer in peers {
        if peer.id == u16::MAX || !ids.insert(peer.id) {
            return Err(invalid("invalid or duplicate replica ID"));
        }
        if peer.endpoint.is_empty() == transactions {
            return Err(invalid(
                "either every voter or none needs a transaction address",
            ));
        }
        peer.address = advertised(&peer.address)?;
        if transactions {
            peer.endpoint = advertised(&peer.endpoint)?;
        }
        if !addresses.insert(peer.address.as_str())
            || (transactions && !addresses.insert(peer.endpoint.as_str()))
        {
            return Err(invalid("duplicate replica address"));
        }
    }
    Ok(())
}

impl crate::node::ReplicaConfig {
    pub(crate) fn advertised_raft(&self) -> &str {
        self.peers
            .iter()
            .find(|p| p.id == self.id)
            .map(|p| p.address.as_str())
            .or(self.address.as_deref())
            .unwrap_or(&self.listen)
    }

    pub(crate) fn transaction_endpoint<'a>(&'a self, listener: &'a str) -> &'a str {
        match self.peers.iter().find(|p| p.id == self.id) {
            Some(peer) => &peer.endpoint,
            None if self.peers.iter().all(|p| p.endpoint.is_empty()) => "",
            None => listener,
        }
    }

    fn normalize(&mut self, transaction: &str, inspection: bool) -> Result<()> {
        use crate::rpc::{advertised, listener};
        self.listen = listener(&self.listen)?;
        if let Some(address) = &mut self.address {
            *address = advertised(address)?;
        }
        if self.id == u16::MAX {
            return Err(invalid("replica ID 65535 is reserved"));
        }
        // A stopped rebuild can obtain its initial voters from the locked
        // journal. Startup still requires a real list before opening files.
        if inspection && !self.create && self.peers.is_empty() {
            return Ok(());
        }
        normalize_voters(&mut self.peers)?;
        if let Some(peer) = self.peers.iter().find(|p| p.id == self.id) {
            if self.address.as_ref().is_some_and(|a| *a != peer.address) {
                return Err(invalid(
                    "conflicting advertised Raft addresses for this server",
                ));
            }
        } else if self.create {
            // A joining server has no local voter entry to supply the
            // advertised addresses for the first image.
            let raft = advertised(self.advertised_raft())?;
            let transactions = !self.peers[0].endpoint.is_empty();
            if transactions {
                advertised(transaction)?;
            }
            if (transactions && raft == transaction)
                || self.peers.iter().any(|p| {
                    p.address == raft
                        || p.endpoint == raft
                        || (transactions && (p.endpoint == transaction || p.address == transaction))
                })
            {
                return Err(invalid("duplicate replica address"));
            }
        }
        Ok(())
    }
}

pub(crate) fn normalize_peers(peers: &mut std::collections::BTreeMap<u32, String>) -> Result<()> {
    for endpoint in peers.values_mut() {
        *endpoint = crate::rpc::advertised(endpoint)?;
    }
    Ok(())
}

pub(crate) fn normalize_directory(
    peers: &mut std::collections::BTreeMap<u32, String>,
    groups: &mut std::collections::BTreeMap<u32, ReplicaSet>,
) -> Result<()> {
    normalize_peers(peers)?;
    for group in groups.values_mut() {
        group.normalize()?;
    }
    Ok(())
}

impl Config {
    pub(crate) fn normalize_addresses(&mut self) -> Result<()> {
        self.listen = crate::rpc::listener(&self.listen)?;
        if let Some(replica) = &mut self.replication {
            replica.normalize(&self.listen, false)?;
        }
        normalize_directory(&mut self.peers, &mut self.replica_groups)
    }

    // Schema validation also runs on borrowed configurations, including
    // offline inspection. Avoid copying any initial application data.
    pub(crate) fn validate_addresses(&self) -> Result<()> {
        let listen = crate::rpc::listener(&self.listen)?;
        if let Some(mut replica) = self.replication.clone() {
            replica.normalize(&listen, true)?;
        }
        normalize_directory(&mut self.peers.clone(), &mut self.replica_groups.clone())
    }
}

pub fn select_nodes(node: Option<Config>, selected: Vec<Config>) -> Result<Vec<Config>> {
    let mut nodes = match (node, selected.is_empty()) {
        (Some(node), true) => vec![node],
        (None, false) => selected,
        _ => return Err(invalid("configure one node or a nonempty nodes list")),
    };
    for node in &mut nodes {crate::manager::configure(node)?;}
    let first = &nodes[0];
    let mut owners = BTreeSet::new();
    let mut listeners = BTreeSet::new();
    let mut directories = BTreeSet::new();
    for node in &nodes {
        node.schema()?;
        if node.nodes != first.nodes
            || node.warehouses_per_shard != first.warehouses_per_shard
            || node.tables != first.tables
            || node.workers != first.workers
        {
            return Err(invalid(
                "colocated shards must share schema, topology and worker count",
            ));
        }
        if !owners.insert(node.owner) {
            return Err(invalid("duplicate colocated shard owner"));
        }
        if nodes.len() > 1 && node.listen.ends_with(":0") {
            return Err(invalid(
                "colocated shards require explicit listener ports for peer routing",
            ));
        }
        if !listeners.insert(&node.listen) {
            return Err(invalid("duplicate listener"));
        }
        if let Some(replica) = &node.replication {
            if !listeners.insert(&replica.listen) {
                return Err(invalid("duplicate Raft listener"));
            }
            if !directories.insert(&replica.directory) {
                return Err(invalid("duplicate persistence directory"));
            }
        }
        if let Some(persistence) = &node.persistence {
            if !directories.insert(&persistence.directory) {
                return Err(invalid("duplicate persistence directory"));
            }
        }
    }
    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replica_configuration_validates_both_addresses_before_open() {
        let node = |address: &str| -> Config {
            serde_json::from_value(serde_json::json!({
                "owner":0, "nodes":1, "listen":"127.0.0.1:08001",
                "tables":[{"id":1,"name":"default","kind":"governed","warehouse":false,"initial_owner":0}],
                "replication":{"id":1, "group":99, "create":true, "directory":"unused",
                    "listen":"0.0.0.0:07001",
                    "peers":[{"id":1,"address":address,"endpoint":"127.0.0.1:8001"}]},
                "replica_groups":{"0":{"group":99,"endpoints":["127.0.0.1:08001"]}}
            })).unwrap()
        };
        let mut ephemeral = node("127.0.0.1:07001");
        ephemeral.listen = "127.0.0.1:0".into();
        ephemeral.schema().unwrap();
        ephemeral.peers.insert(0, ephemeral.listen.clone());
        let error = select_nodes(Some(ephemeral), vec![]).unwrap_err();
        assert_eq!(error.code, ErrorCode::Invalid);
        assert!(error.message.contains("nonzero"), "{error:?}");
        let mut offline = node("127.0.0.1:07001");
        let joining = offline.replication.as_mut().unwrap();
        joining.create = false;
        joining.peers.clear();
        offline.schema().unwrap();
        assert_eq!(
            select_nodes(Some(offline), vec![]).unwrap_err().code,
            ErrorCode::Invalid
        );
        let mut nodes = select_nodes(Some(node("127.0.0.1:07001")), vec![]).unwrap();
        let normalized = nodes.remove(0);
        assert_eq!(normalized.listen, "127.0.0.1:8001");
        assert_eq!(normalized.replica_groups[&0].endpoints, ["127.0.0.1:8001"]);
        let raft = normalized.replication.unwrap();
        assert_eq!(raft.listen, "0.0.0.0:7001");
        assert_eq!(raft.peers[0].address, "127.0.0.1:7001");
        for bad in [
            "hostname:7",
            "[::1]:7",
            "0.0.0.0:7",
            "224.1.1.1:7",
            "127.0.0.1:0",
            "127.0.0.1:08001",
        ] {
            let invalid = node(bad);
            assert_eq!(
                invalid.schema().err().expect("invalid peer").code,
                ErrorCode::Invalid,
                "{bad}"
            );
            assert_eq!(
                select_nodes(Some(invalid), vec![]).unwrap_err().code,
                ErrorCode::Invalid
            );
        }
    }
}
