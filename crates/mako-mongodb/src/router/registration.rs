//! Registration and retries against the config shard and a startup peer.
//! The seed list can select an existing peer but cannot supply an endpoint.
use super::*;
use crate::server_admin::parse_host;
use crate::storage::routing::invalid;

/// The config server must remain discoverable after its data role
/// is removed. A combined config shard contributes just one key.
pub(super) fn shard_map(config: &str, member: &str, shards: Vec<Document>) -> Result<Document> {
    let mut addresses = doc! {"config":config};
    let mut hosts = doc! {member:"config"};
    let mut connections = doc! {config:"config"};
    for row in shards {
        let name = row.get_str("_id").map_err(|_| invalid())?;
        let address = row.get_str("host").map_err(|_| invalid())?;
        if name == "config" && address == config {
            continue;
        }
        let (set, endpoints) = address.split_once('/').ok_or_else(invalid)?;
        if name.is_empty()
            || set.is_empty()
            || addresses.contains_key(name)
            || connections.contains_key(address)
        {
            return Err(invalid());
        }
        addresses.insert(name, address);
        connections.insert(address, name);
        for endpoint in endpoints.split(',') {
            if endpoint.is_empty() || hosts.contains_key(endpoint) {
                return Err(invalid());
            }
            hosts.insert(endpoint, name);
        }
    }
    Ok(doc! {"map":addresses, "hosts":hosts,"connStrings":connections, "ok":1.0})
}

fn syntax(message: impl Into<String>) -> Error {
    Error::new(9, "FailedToParse", message)
}

fn conflict(message: impl Into<String>) -> Error {
    Error::new(20, "IllegalOperation", message)
}

fn local(host: &str) -> bool {
    host == "localhost" || host.starts_with("127.") || host == "::1" || host.starts_with('/')
}

fn display(host: &str, port: u16) -> String {
    if host.contains('/') {
        host.to_owned()
    } else if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

struct Seeds<'a> {
    set: Option<&'a str>,
    contains_member: bool,
    contains_alias: bool,
    mixed: Option<String>,
}

impl<'a> Seeds<'a> {
    fn parse(input: &'a str, member: &str) -> Result<Self> {
        let (host, port) = parse_host(member)?;
        let port = port.unwrap_or(27017);
        let (mut set, mut seeds) = match input.split_once('/') {
            Some((set, seeds)) if !set.is_empty() => (Some(set), seeds),
            _ => (None, input),
        };
        if set.is_none() && seeds.contains(',') {
            return Err(syntax(if seeds.matches(',').count() == 2 {
                "mirrored config server connections are not supported; for config server replica sets be sure to use the replica set connection string".to_owned()
            } else {
                format!("invalid url [{input}]")
            }));
        }
        // A router parses the URL, then the config server parses the
        // resulting connection string. Keep their seed validation order.
        let mut missing_set = false;
        if set.is_some() {
            if let Some((prefix, rest)) = seeds.split_once('/') {
                missing_set = prefix.is_empty();
                set = Some(prefix);
                seeds = rest;
                if !missing_set {
                    if let Some((_, hosts)) = seeds.split_once('/') {
                        seeds = hosts;
                    }
                }
            }
        }
        let mut parsed = Self {
            set,
            contains_member: false,
            contains_alias: false,
            mixed: None,
        };
        for seed in seeds.split(',') {
            let (name, service) = parse_host(seed)?;
            let service = service.unwrap_or(27017);
            if local(name) != local(host) && parsed.mixed.is_none() {
                parsed.mixed = Some(format!(
                    "Can't use localhost as a shard since all shards need to communicate. Either use all shards and configdbs in localhost or all in actual IPs. host: {} isLocalHost:{}",
                    display(name, service), u8::from(local(name))
                ));
            }
            if service == port {
                parsed.contains_member |= host == name;
                parsed.contains_alias |= matches!(
                    (host, name),
                    ("127.0.0.1", "localhost") | ("localhost", "127.0.0.1")
                );
            }
        }
        if missing_set {
            return Err(syntax(
                "Must specify set name for replica set ConnectionStrings",
            ));
        }
        Ok(parsed)
    }
}

pub(super) fn add(
    store: &Store,
    worker: &mut Worker,
    cmd: &Document,
    key: &str,
    address: &str,
) -> Result<Document> {
    let input = cmd
        .get_str(key)
        .map_err(|_| syntax("The first argument to addShard must be a string"))?;
    let (set, host) = address
        .split_once('/')
        .ok_or_else(|| Error::new(1, "InternalError", "Invalid config replica set address"))?;
    let seeds = Seeds::parse(input, host)?;
    let name = cmd
        .get("name")
        .map(|v| {
            v.as_str().ok_or_else(|| {
                Error::new(
                    14,
                    "TypeMismatch",
                    format!(
                        "\"name\" had the wrong type. Expected string, found {}",
                        crate::command::bson_type_name(v)
                    ),
                )
            })
        })
        .transpose()?;
    if cmd.contains_key("maxSize") {
        return Err(Error::new(
            72,
            "InvalidOptions",
            "addShard no longer supports maxSize field",
        ));
    }
    if let Some(reason) = seeds.mixed {
        return Err(Error::new(72, "InvalidOptions", reason));
    }
    if name == Some("") {
        return Err(Error::bad_value("shard name cannot be empty"));
    }
    let active = store.read_transaction(worker, |tx| Ok(tx.config_shard()?.is_some()))?;
    if active {
        if seeds.set == Some(set) {
            if name.is_some_and(|s| s != "config") {
                return Err(conflict(format!(
                    "A shard already exists containing the replica set '{set}'"
                )));
            }
            if seeds.contains_member {
                return Ok(doc! {"shardAdded":"config","ok":1.0});
            }
            return Err(conflict(format!(
                "A shard named {set} containing the replica set '{set}' already exists"
            )));
        }
        if seeds.contains_member {
            return Err(conflict(format!(
                "'{host}' is already a member of the existing shard '{address}' (config)."
            )));
        }
    }
    if seeds.contains_member || seeds.contains_alias {
        if seeds.set == Some(set) {
            return Err(Error::new(
                96,
                "OperationFailed",
                format!("Cannot add {input} as a shard since it is a config server"),
            ));
        }
        if seeds.set.is_none() {
            return Err(Error::new(96, "OperationFailed", format!("host is part of set {set}; use replica set url format <setname>/<server1>,<server2>, ...")));
        }
    }
    let peer = store
        .replica
        .get()
        .and_then(|node| node.shard_peer.as_ref())
        .filter(|peer| !peer.config && peer.address == input)
        .ok_or_else(|| {
            Error::unsupported("Adding a separate shard requires a configured data owner")
        })?;
    let id = name.unwrap_or(peer.set());
    if id == "config" || id.contains('\0') {
        return Err(conflict("Invalid name for a separate data shard"));
    }
    let current = store.read_transaction(worker, |tx| tx.registered_shards())?;
    if let Some(registered) = current.iter().find(|row| row.get_str("host") == Ok(input)) {
        if registered.get_str("_id") == Ok(id) {
            return Ok(doc! {"shardAdded":id,"ok":1.0});
        }
        return Err(conflict(
            "The data member already belongs to a different shard",
        ));
    }
    // No transaction or catalog lock spans the outbound readiness probe.
    peer.check_empty(address)?;
    store.transaction(worker, |tx| tx.register_data_shard(&peer.address, id))?;
    Ok(doc! {"shardAdded":id,"ok":1.0})
}
