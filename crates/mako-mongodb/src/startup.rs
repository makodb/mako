//! Command-line options accepted by the compatibility server.
//! Only flags validated here can be reported by getCmdLineOpts.
use crate::session_options;
use bson::{doc, Bson, Document};
use std::num::NonZeroUsize;

pub struct Startup {
    pub bind: String,
    pub dbpath: String,
    pub(crate) replica_set: Option<String>,
    pub router: Option<std::net::SocketAddr>,
    pub second_router: Option<std::net::SocketAddr>,
    pub(crate) shard_peer: Option<crate::router::peer::Peer>,
    pub(crate) peers: Option<crate::replica::peers::Peers>,
    pub(crate) oplog: crate::replica::oplog::Options,
    pub(crate) limits: std::sync::Arc<crate::parameters::Limits>,
    pub max_connections: Option<NonZeroUsize>,
    pub(crate) sessions: session_options::Options,
    pub(crate) allow_disk: bool,
    pub(crate) scripting: bool,
    pub(crate) authentication: crate::authorization::Settings,
    pub(crate) log: Option<crate::server_admin::LogOptions>,
    pub(crate) tls: crate::tls::Listener,
    pub(crate) response: Document,
}

impl Startup {
    pub fn open_store(
        &self,
    ) -> Result<std::sync::Arc<crate::storage::Store>, Box<dyn std::error::Error>> {
        match (&self.peers, &self.replica_set) {
            (Some(peers), Some(name)) => peers.open(
                std::path::Path::new(&self.dbpath),
                name,
                self.limits.promotion(),
            ),
            (None, Some(name)) if self.router.is_some() => Ok(
                crate::storage::Store::open_config_server(&self.dbpath, name)?,
            ),
            _ => Ok(crate::storage::Store::open(&self.dbpath)?),
        }
    }

    /// Return None when --help was requested. The embedded server never
    /// reads or exposes its host application's process arguments.
    pub fn parse(argv: Vec<String>) -> Result<Option<Self>, String> {
        let mut bind = None;
        let mut dbpath = None;
        let mut replica_set = None;
        let mut router = None;
        let mut second_router = None;
        let mut shard_server = false;
        let mut shard_peer = None;
        let mut endpoints = None;
        let mut bootstrap = None;
        let mut oplog = crate::replica::oplog::Options::default();
        let limits = std::sync::Arc::new(crate::parameters::Limits::default());
        let mut max_connections = None;
        let mut sessions = session_options::Options::default();
        let mut allow_disk = true;
        let mut scripting = true;
        let mut authorization = None;
        let mut authentication = crate::authorization::Settings::default();
        let mut tls = crate::tls::Options::default();
        let mut logpath = None;
        let mut log_rotate = None;
        let mut log_append = false;
        let mut parameters = std::collections::BTreeMap::new();
        let mut args = argv.iter().skip(1);
        while let Some(argument) = args.next() {
            match argument.as_str() {
                flag if tls.argument(flag, &mut args)? => (),
                "--logpath" => {
                    let path = args
                        .next()
                        .filter(|s| !s.is_empty())
                        .ok_or("--logpath requires a file name")?;
                    if logpath.replace(path.as_str()).is_some() {
                        return Err("duplicate --logpath".into());
                    }
                }
                "--logRotate" => {
                    let mode = args.next().ok_or("--logRotate requires rename or reopen")?;
                    if log_rotate.replace(mode.as_str()).is_some() {
                        return Err("duplicate --logRotate".into());
                    }
                }
                "--logappend" => log_append = true,
                "--noscripting" => scripting = false,
                "--oplogSize" => {
                    let mb = args
                        .next()
                        .and_then(|v| v.parse::<i64>().ok())
                        .filter(|v| (1..=crate::replica::oplog::MAX_MB).contains(v))
                        .ok_or("--oplogSize requires a positive integer size in megabytes")?;
                    if oplog.size_mb.replace(mb).is_some() {
                        return Err("duplicate --oplogSize".into());
                    }
                }
                "--oplogMinRetentionHours" => {
                    let hours = args
                        .next()
                        .and_then(|v| v.parse::<f64>().ok())
                        .filter(|v| v.is_finite() && *v >= 0.0)
                        .ok_or("--oplogMinRetentionHours requires a finite nonnegative number")?;
                    if oplog.hours.replace(hours).is_some() {
                        return Err("duplicate --oplogMinRetentionHours".into());
                    }
                }
                "--shardsvr" => {
                    if std::mem::replace(&mut shard_server, true) {
                        return Err("duplicate --shardsvr".into());
                    }
                }
                "--makoConfig" | "--makoShard" => {
                    let endpoint = args.next().ok_or("expected a local replica set address")?;
                    let peer =
                        crate::router::peer::Peer::parse(endpoint, argument == "--makoConfig")?;
                    if shard_peer.replace(peer).is_some() {
                        return Err("specify one local shard peer".into());
                    }
                }
                "--makoRouter" | "--makoSecondRouter" => {
                    let value = args
                        .next()
                        .and_then(|v| v.parse::<std::net::SocketAddr>().ok())
                        .filter(|v| v.ip().is_loopback())
                        .ok_or_else(|| {
                            format!("{argument} requires a loopback IP address and port")
                        })?;
                    let slot = if argument == "--makoRouter" {
                        &mut router
                    } else {
                        &mut second_router
                    };
                    if slot.replace(value).is_some() {
                        return Err(format!("duplicate {argument}"));
                    }
                }
                "--makoRaftPeers" => {
                    let value = args
                        .next()
                        .ok_or("--makoRaftPeers requires a list of addresses")?;
                    if endpoints.replace(value).is_some() {
                        return Err("duplicate --makoRaftPeers".into());
                    }
                }
                "--makoRaftBootstrap" => {
                    let id = args
                        .next()
                        .and_then(|s| s.parse::<u64>().ok())
                        .filter(|n| *n > 0)
                        .ok_or("--makoRaftBootstrap requires a positive group number")?;
                    if bootstrap.replace(id).is_some() {
                        return Err("duplicate --makoRaftBootstrap".into());
                    }
                }
                "--replSet" => {
                    let name = args.next().ok_or("--replSet requires a set name")?;
                    if name.is_empty()
                        || name
                            .bytes()
                            .any(|b| b.is_ascii_whitespace() || b"/,\0".contains(&b))
                    {
                        return Err("--replSet requires a single nonempty set name".into());
                    }
                    if replica_set.replace(name.clone()).is_some() {
                        return Err("duplicate --replSet".into());
                    }
                }
                "--auth" | "--noauth" => {
                    let enabled = argument == "--auth";
                    if authorization
                        .replace(enabled)
                        .is_some_and(|old| old != enabled)
                    {
                        return Err("--auth and --noauth cannot be combined".into());
                    }
                }
                "--bind" => bind = Some(args.next().ok_or("--bind requires an address")?.clone()),
                "--dbpath" => {
                    dbpath = Some(args.next().ok_or("--dbpath requires a directory")?.clone())
                }
                "--maxConns" => {
                    max_connections = Some(
                        args.next()
                            .ok_or("--maxConns requires a value")?
                            .parse::<NonZeroUsize>()
                            .map_err(|_| "--maxConns requires a positive integer")?,
                    );
                }
                "--setParameter" => {
                    let parameter = args.next().ok_or("--setParameter requires name=value")?;
                    let (name, value) = parameter
                        .split_once('=')
                        .ok_or("--setParameter requires name=value")?;
                    if name == "allowDiskUseByDefault" {
                        allow_disk = match value {
                            "true" | "1" => true,
                            "false" | "0" => false,
                            _ => return Err("allowDiskUseByDefault must be boolean".into()),
                        };
                    } else if !limits.startup(name, value)?
                        && !authentication.startup(name, value)?
                    {
                        sessions.set_parameter(parameter)?;
                    }
                    parameters.insert(name, value);
                }
                "--help" => return Ok(None),
                _ => return Err(format!("unknown argument {argument}")),
            }
        }
        let dbpath = dbpath.ok_or("--dbpath is required")?;
        let peers = match endpoints {
            Some(_) if replica_set.is_none() => {
                return Err("--makoRaftPeers requires --replSet".into())
            }
            Some(value) => Some(crate::replica::peers::Peers::parse(
                value,
                bind.as_deref().ok_or("--makoRaftPeers requires --bind")?,
                bootstrap,
            )?),
            None if bootstrap.is_some() => {
                return Err("--makoRaftBootstrap requires --makoRaftPeers".into())
            }
            None => None,
        };
        let mut parsed = Document::new();
        let log =
            crate::server_admin::LogOptions::parse(logpath, log_rotate, log_append, &mut parsed)?;
        if let Some(endpoint) = router {
            if replica_set.is_none() || peers.is_some() {
                return Err("--makoRouter requires a single-member --replSet".into());
            }
            let mut sharding = doc! {"clusterRole":"configsvr", "makoRouter":endpoint.to_string()};
            if let Some(other) = second_router {
                if other == endpoint && other.port() != 0 {
                    return Err("router listeners require distinct addresses".into());
                }
                sharding.insert("makoSecondRouter", other.to_string());
            }
            parsed.insert("sharding", sharding);
        } else if second_router.is_some() {
            return Err("--makoSecondRouter requires --makoRouter".into());
        }
        let mut net = Document::new();
        let mut port = None;
        if let Some(address) = &bind {
            let (host, number) = address
                .rsplit_once(':')
                .ok_or("--bind requires host:port")?;
            net.insert("bindIp", host.trim_start_matches('[').trim_end_matches(']'));
            port = Some(
                number
                    .parse::<u16>()
                    .map_err(|_| "--bind requires a valid port")?,
            );
        }
        if let Some(limit) = max_connections {
            let n = limit.get();
            let value = if let Ok(count) = i32::try_from(n) {
                Bson::Int32(count)
            } else if let Ok(count) = i64::try_from(n) {
                Bson::Int64(count)
            } else {
                Bson::String(n.to_string())
            };
            net.insert("maxIncomingConnections", value);
        }
        if let Some(port) = port {
            net.insert("port", i32::from(port));
        }
        let tls = tls.configure(&mut net)?;
        if shard_server {
            if router.is_some() || peers.is_some() || replica_set.is_none() {
                return Err("--shardsvr requires a separate single-member replica set".into());
            }
            parsed.insert("sharding", doc! {"clusterRole":"shardsvr"});
        }
        if let Some(peer) = &shard_peer {
            if parameters.contains_key(crate::parameters::HISTORY) {
                return Err(crate::parameters::SHARDED_HISTORY.into());
            }
            if peer.config != shard_server || (!shard_server && router.is_none()) {
                return Err("use --makoConfig on a shard server or --makoShard on a router".into());
            }
            if replica_set.as_deref() == Some(peer.set()) {
                return Err("shard and config set names must be distinct".into());
            }
            if authorization == Some(true) || tls.mode("tlsMode") != "disabled" {
                return Err(
                    "local shard peers require the unauthenticated loopback profile".into(),
                );
            }
            if let Some(value) = &bind {
                let endpoint = value.parse().map_err(|_| "expected a loopback address")?;
                peer.check_listener(endpoint, !shard_server)
                    .map_err(|e| e.to_string())?;
            }
            parsed
                .get_document_mut("sharding")
                .expect("sharding role")
                .insert(peer.option(), peer.address.as_str());
        }
        if !net.is_empty() {
            parsed.insert("net", net);
        }
        let mut replication = Document::new();
        if let Some(mb) = oplog.size_mb {
            replication.insert("oplogSizeMB", crate::capped::number(mb));
        }
        if let Some(name) = &replica_set {
            replication.insert("replSet", name);
        }
        if !replication.is_empty() {
            parsed.insert("replication", replication);
        }
        let mut security = Document::new();
        if let Some(enabled) = authorization {
            security.insert(
                "authorization",
                if enabled { "enabled" } else { "disabled" },
            );
        }
        if !scripting {
            security.insert("javascriptEnabled", false);
        }
        if !security.is_empty() {
            parsed.insert("security", security);
        }
        if !parameters.is_empty() {
            let mut settings = Document::new();
            for (key, value) in parameters {
                settings.insert(key, value);
            }
            parsed.insert("setParameter", settings);
        }
        let mut storage = doc! {"dbPath":&dbpath};
        if let Some(hours) = oplog.hours {
            storage.insert("oplogMinRetentionHours", hours);
        }
        parsed.insert("storage", storage);
        authentication.enabled = authorization.unwrap_or(false);
        Ok(Some(Self {
            bind: bind.unwrap_or_else(|| "127.0.0.1:27017".to_owned()),
            dbpath,
            replica_set,
            router,
            second_router,
            shard_peer,
            peers,
            oplog,
            limits,
            max_connections,
            sessions,
            allow_disk,
            scripting,
            tls,
            log,
            authentication,
            response: doc! {"argv":argv,"parsed":parsed,"ok":1.0},
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_reports_only_explicit_validated_settings() {
        let command = ["mako-mongodb", "--dbpath", "data"];
        let defaults = Startup::parse(command.map(str::to_owned).to_vec())
            .unwrap()
            .unwrap();
        assert_eq!(defaults.bind, "127.0.0.1:27017");
        assert_eq!(
            defaults.response,
            doc! {"argv":command.to_vec(),"parsed":{"storage":{"dbPath":"data"}},"ok":1.0}
        );
        let args = [
            "mako-mongodb",
            "--bind",
            "[::1]:0",
            "--dbpath",
            "data",
            "--maxConns",
            "128",
            "--setParameter",
            "maxSessions=1024",
            "--setParameter",
            "enableTestCommands=true",
        ];
        let startup = Startup::parse(args.map(str::to_owned).to_vec())
            .unwrap()
            .unwrap();
        assert!(startup.sessions.enable_test_commands);
        assert_eq!(startup.sessions.maximum, 1024);
        assert_eq!(startup.max_connections.unwrap().get(), 128);
        assert_eq!(
            startup.response,
            doc! {"argv":args.to_vec(),"parsed":{
                "net":{"bindIp":"::1","maxIncomingConnections":128,"port":0},
                "setParameter":{"enableTestCommands":"true","maxSessions":"1024"},
                "storage":{"dbPath":"data"}
            },"ok":1.0}
        );
    }

    #[test]
    fn startup_rejects_invalid_or_unknown_arguments() {
        for tail in [
            ["--auth", "--noauth"],
            ["--setParameter", "enableLocalhostAuthBypass=bad"],
            ["--maxConns", "0"],
            ["--bind", "x:99999"],
            ["--setParameter", "privateKey=value"],
            ["--unknown", "option"],
        ] {
            let args = ["mako-mongodb", "--dbpath", "data"]
                .into_iter()
                .chain(tail)
                .map(str::to_owned)
                .collect();
            assert!(Startup::parse(args).is_err());
        }
    }
}
