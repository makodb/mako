//! Lifecycle, local log buffers and standalone egress diagnostics.
use crate::{
    administrative::Request,
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    error::{Error, Result},
    operation, request_metadata,
};
use bson::{doc, Bson, Document};
use std::collections::HashSet;

mod address;
pub(crate) use address::{address as validate_host, parse as parse_host};
mod host;
mod log_file;
mod logs;
mod metrics;
mod status;
pub(crate) use log_file::LogOptions;
pub(crate) use logs::Logs;
pub(crate) use metrics::{reads, writes, Clients, Metrics, OplogEvent, WriteTimer};

pub(crate) struct Command {
    pub name: &'static str,
    help: &'static str,
    admin: bool,
}

const fn command(name: &'static str, help: &'static str, admin: bool) -> Command {
    Command { name, help, admin }
}

pub(crate) const COMMANDS:&[Command]=&[
    command("shutdown","Shuts down the database. Must be run against the admin database and either (1) run from localhost or (2) run while authenticated with the shutdown privilege. If the node is the primary of a replica set, waits up to 'timeoutSecs' for an electable node to be caught up before stepping down. If 'force' is false and no electable node was able to catch up, does not shut down. If the node is in state SECONDARY after the attempted stepdown, any remaining time in 'timeout' is used for quiesce mode, where the database continues to allow operations to run, but directs clients to route new operations to other replica set members.",true),
    command("dropConnections","Drop egress connections to specified host and port",true),
    command("connPoolSync","internal",false),
    command("features","no help defined",false),
    command("connPoolStats","stats about connections between servers in a replica set or sharded cluster.",false),
    command("rotateCertificates","Rotate certificates for new SSL connections",true),
    command("logRotate","no help defined",true),
    command("getLog","{ getLog : '*' }  OR { getLog : 'global' }",true),
    command("hostInfo","no help defined",false),
    command("serverStatus","returns lots of administrative server statistics. Optionally set {..., all: 1} to retrieve all server status sections.",false),
    command("top","usage by collection, in micros ",true),
    command("profile","controls the behaviour of the performance profiler, the fraction of eligible operations which are sampled for logging/profiling, and the threshold duration at which ops become eligible. See http://docs.mongodb.org/manual/reference/command/profile",false),
];

pub(crate) fn lookup(name: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.name == name)
}

impl Command {
    pub fn descriptor(&self) -> Document {
        doc! {"help":self.help,"requiresAuth":true,"secondaryOk":true,"adminOnly":self.admin,"apiVersions":[],"deprecatedApiVersions":[]}
    }

    pub fn execute(
        &self,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
        backend: Option<(&crate::document::Engine, &mut crate::storage::Worker)>,
    ) -> Result<Document> {
        let name = self.name;
        if name == "profile" {
            let req = Request::legacy(command, raw, name, sequences)?;
            return crate::profiler::execute(command, &req, self.help, backend);
        }
        let legacy = matches!(
            name,
            "connPoolStats" | "connPoolSync" | "getLog" | "serverStatus" | "top"
        );
        let req = if legacy {
            Request::legacy(command, raw, name, sequences)?
        } else {
            Request::parse(command, raw, name, false)?
        };
        let target = req.fields.0[0].value.as_ref();
        let mut hosts = false;
        let mut reset_oid = false;
        let mut message = None;
        let mut seen = HashSet::new();
        for field in &req.fields.0[1..] {
            let value = field.value.as_ref();
            match (name, field.name.as_str()) {
                ("connPoolStats" | "connPoolSync" | "getLog" | "serverStatus" | "top", _) => {
                    continue
                }
                ("features", Some("oidReset")) => {
                    if field.is_null() {
                        continue;
                    }
                    if value.as_bool().is_none() && crate::compare::rank(value) != 10 {
                        return Err(wrong_types(
                            "features.oidReset",
                            value,
                            "bool, double, long, decimal, int",
                        ));
                    }
                    reset_oid = crate::operation_command::truthy(value)?;
                }
                ("shutdown", Some("force")) => {
                    if field.is_null() {
                        continue;
                    }
                    if value.as_bool().is_none() {
                        return Err(wrong_type("shutdown.force", value, "bool"));
                    }
                }
                ("shutdown", Some("timeoutSecs")) => {
                    if field.is_null() {
                        continue;
                    }
                    if crate::compare::rank(value) != 10 {
                        return Err(wrong_types(
                            "shutdown.timeoutSecs",
                            value,
                            "decimal, double, int, long",
                        ));
                    }
                }
                ("dropConnections", Some("hostAndPort")) => {
                    if field.is_null() {
                        continue;
                    }
                    address::validate(value)?;
                    hosts = true;
                }
                ("rotateCertificates", Some("message")) => {
                    if field.is_null() {
                        continue;
                    }
                    message = Some(value.as_str().ok_or_else(|| {
                        wrong_type("rotateCertificates.message", value, "string")
                    })?);
                }
                (_, Some(key)) if request_metadata::FIELDS.contains(&key) => continue,
                _ => return Err(unknown(name, &field.name)),
            }
            field.check_duplicate(&mut seen, name)?;
        }
        match name {
            "dropConnections" if !hosts => return Err(missing("dropConnections.hostAndPort")),
            "connPoolStats" | "connPoolSync" | "getLog" | "serverStatus" | "top" => {
                if let Some(ns) = target.as_string_bytes() {
                    crate::deployment_command::legacy_name(ns)?;
                }
            }
            "logRotate"
                if target.as_bool().is_none()
                    && target.as_str().is_none()
                    && crate::compare::rank(target) != 10 =>
            {
                return Err(wrong_types("logRotate.logRotate", target, ""));
            }
            _ => (),
        }
        if req.help_requested()? {
            return Ok(doc! {"help":format!("help for: {name} {}",self.help),"ok":1.0});
        }
        operation::set_deadline(req.options(self.admin)?);
        if name == "features" {
            crate::session_cache::check_interrupt()?;
            return Ok(crate::object_id::features(reset_oid));
        }
        let registry = operation::registry()?;
        match name {
            "shutdown" => {
                // Stepdown and replica quiescence do not apply to a standalone.
                // The listener closes sockets, interrupts work and joins all
                // workers. No command reply is sent on a successful shutdown.
                registry.request_shutdown()?;
            }
            "connPoolStats" => return Ok(empty_pool()),
            "hostInfo" => return Ok(host::info(registry.host())),
            "serverStatus" => return status::describe(&registry, &req, backend),
            "top" => return Ok(registry.metrics.top()),
            // The embedded router has no pool of outgoing MongoDB
            // connections. Raft and one-shot output sockets are separate.
            "dropConnections" | "connPoolSync" => (),
            // getLog parses its typed argument only after legacy admission.
            "getLog" => {
                for field in &req.fields.0[1..] {
                    if !field
                        .name
                        .as_str()
                        .is_some_and(|key| request_metadata::FIELDS.contains(&key))
                    {
                        return Err(unknown(name, &field.name));
                    }
                }
                if req.fields.0[0].is_null() {
                    return Err(missing("getLog.getLog"));
                }
                let log = target
                    .as_str()
                    .ok_or_else(|| wrong_type("getLog.getLog", target, "string"))?;
                return registry.logs.read(log);
            }
            "logRotate" => {
                if target.as_str().is_some_and(|log| log != "server") {
                    return Err(Error::new(
                        4,
                        "NoSuchKey",
                        "Log rotation failed due to one or more errors",
                    ));
                }
                registry.logs.rotate(command.get_str("comment").ok())?;
            }
            "rotateCertificates" => {
                let rotated = if let Some((engine, _)) = backend {
                    engine.tls().rotate()?
                } else {
                    false
                };
                registry
                    .logs
                    .certificates(message.or(rotated.then_some("TLS certificates rotated")));
            }
            _ => unreachable!(),
        }
        Ok(doc! {"ok":1.0})
    }
}

fn empty_pool() -> Document {
    let mut waits = doc! {"(-inf, 0ms)":{"count":0_i64}};
    for lower in (0..1000).step_by(50) {
        waits.insert(
            format!("[{lower}ms, {}ms)", lower + 50),
            doc! {"count":0_i64},
        );
    }
    waits.insert("[1000ms, inf)", doc! {"count":0_i64});
    waits.insert("totalCount", 0_i64);
    doc! {"numClientConnections":0,"numAScopedConnections":0,"totalInUse":0,
    "totalAvailable":0,"totalLeased":0,"totalCreated":0,"totalRefreshing":0,
    "totalRefreshed":0,"totalWasNeverUsed":0,"acquisitionWaitTimes":waits,
    "pools":{},"hosts":{},"numReplicaSetMonitorsCreated":0,"replicaSets":{},"ok":1.0}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    #[test]
    fn unauthenticated_shutdown_checks_real_loopback_address() {
        for (peer, allowed) in [
            (Some("127.0.0.1:1"), true),
            (Some("[::1]:99"), true),
            (Some("[::ffff:127.0.0.1]:6"), true),
            (Some("192.0.2.1:3"), false),
            (Some("[2001:db8::1]:3"), false),
            (Some("localhost:1"), false),
            (None, false),
        ] {
            let stop = Arc::new(AtomicBool::new(false));
            let registry = operation::Registry::listening("test".into(), Arc::clone(&stop), 4);
            let connection = registry.connect(1, peer.map(String::from)).unwrap();
            let command = doc! {"shutdown":1,"comment":"127.0.0.1","force":true,"$db":"admin"};
            let _scope = connection.begin(&command).unwrap();
            let result = lookup("shutdown")
                .unwrap()
                .execute(&command, None, false, None);
            if allowed {
                assert!(result.is_ok(), "{peer:?}: {result:?}");
            } else {
                assert_eq!(result.unwrap_err().code, 13);
            }
            assert_eq!(stop.load(Ordering::Acquire), allowed);
        }
    }

    #[test]
    fn stop_interrupts_active_work_and_refuses_next_request() {
        let stop = Arc::new(AtomicBool::new(false));
        let registry = operation::Registry::listening("test".into(), Arc::clone(&stop), 4);
        let client = registry.connect(42, Some("127.0.0.1:4000".into())).unwrap();
        let cmd = doc! {"find":"c","$db":"test"};
        {
            let _scope = client.begin(&cmd).unwrap();
            stop.store(true, Ordering::Release);
            registry.interrupt_all();
            assert_eq!(
                crate::session_cache::check_interrupt().unwrap_err().code,
                11600
            );
        }
        assert_eq!(client.begin(&cmd).err().unwrap().code, 11600);
    }
}
