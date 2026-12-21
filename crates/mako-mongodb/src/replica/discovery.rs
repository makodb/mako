//! Discovery and logical time for a local replica set member.
use super::*;
use crate::ddl_request::{missing, wrong_type};
use bson::{spec::BinarySubtype, Binary};

fn date(ts: Timestamp) -> DateTime {
    DateTime::from_millis(i64::from(ts.time) * 1000)
}

fn awaitable(command: &Document) -> Result<Option<(ObjectId, i64, Duration)>> {
    let mut version = None;
    let mut wait = None;
    for (field, v) in command {
        if matches!(v, Bson::Null | Bson::Undefined) {
            continue;
        }
        match field.as_str() {
            Some("topologyVersion") => {
                let path = "hello.topologyVersion";
                let doc = v
                    .as_document()
                    .ok_or_else(|| wrong_type(path, v, "object"))?;
                let mut process = None;
                let mut counter = None;
                for (key, value) in doc {
                    match (key.as_str(), value) {
                        (Some("counter" | "processId"), Bson::Null | Bson::Undefined) => (),
                        (Some("counter"), Bson::Int64(n)) => counter = Some(*n),
                        (Some("processId"), Bson::ObjectId(id)) => process = Some(*id),
                        (Some("counter"), _) => {
                            return Err(wrong_type("hello.topologyVersion.counter", value, "long"))
                        }
                        (Some("processId"), _) => {
                            return Err(wrong_type(
                                "hello.topologyVersion.processId",
                                value,
                                "objectId",
                            ))
                        }
                        _ => return Err(crate::ddl_request::unknown(path, key)),
                    }
                }
                let counter = counter.ok_or_else(|| missing("hello.topologyVersion.counter"))?;
                let process = process.ok_or_else(|| missing("hello.topologyVersion.processId"))?;
                if counter < 0 {
                    return Err(Error::new(
                        31372,
                        "Location31372",
                        "topologyVersion must have a non-negative counter",
                    ));
                }
                version = Some((process, counter));
            }
            Some("maxAwaitTimeMS") => {
                let ms = crate::key::numeric_i64(v)?.ok_or_else(|| {
                    crate::ddl_request::wrong_types(
                        "hello.maxAwaitTimeMS",
                        v,
                        "long, int, decimal, double",
                    )
                })?;
                let ms = u64::try_from(ms).map_err(|_| {
                    Error::bad_value(format!(
                        "BSON field 'maxAwaitTimeMS' value must be >= 0, actual value '{ms}'"
                    ))
                })?;
                wait = Some(Duration::from_millis(ms.max(500)));
            }
            _ => (),
        }
    }
    match (version, wait) {
        (None, None) => Ok(None),
        (Some((p, n)), Some(d)) => Ok(Some((p, n, d))),
        (Some(_), None) => Err(Error::new(
            31368,
            "Location31368",
            "A request with a 'topologyVersion' must include 'maxAwaitTimeMS'",
        )),
        _ => Err(Error::new(
            31368,
            "Location31368",
            "A request with 'maxAwaitTimeMS' must include a 'topologyVersion'",
        )),
    }
}

/// Standalone servers advertise a stable version for their listener lifetime.
/// Monitoring clients can wait for it just as they do on a member.
pub(crate) fn standalone(
    process: ObjectId,
    command: &Document,
    name: &str,
    reply: &mut Document,
) -> Result<()> {
    if let Some((requested, counter, wait)) = awaitable(command)? {
        if requested == process {
            if counter > 0 {
                return Err(Error::new(51764,"Location51764",format!("Received a topology version with counter: {counter} which is greater than the server topology version counter: 0")));
            }
            let start = Instant::now();
            while let Some(left) = wait.checked_sub(start.elapsed()) {
                crate::operation::check_wait()?;
                std::thread::sleep(left.min(Duration::from_millis(50)));
            }
        }
    }
    if !command.contains_key("helloOk") {
        reply.remove("helloOk");
    }
    if name != "hello" {
        reply.remove("isWritablePrimary");
    }
    reply.insert(
        "topologyVersion",
        doc! {"processId":process,"counter":0_i64},
    );
    reply.insert("localTime", DateTime::now());
    Ok(())
}

impl Node {
    fn version(&self, state: &Topology) -> Document {
        doc! {"processId":self.process,"counter":state.counter}
    }

    pub(crate) fn hello(
        &self,
        command: &Document,
        name: &str,
        reply: &mut Document,
        routed: bool,
    ) -> Result<()> {
        let mut state = self.lock()?;
        if let Some((process, counter, wait)) = awaitable(command)? {
            if self.process == process {
                if counter > state.counter {
                    return Err(Error::new(31382,"Location31382",format!(
                        "Received a topology version with counter: {counter} which is greater than the server topology version counter: {}",state.counter)));
                }
                let start = Instant::now();
                while counter == state.counter && start.elapsed() < wait {
                    crate::operation::check_wait()?;
                    let timeout = wait
                        .saturating_sub(start.elapsed())
                        .min(Duration::from_millis(50));
                    state = self
                        .changed
                        .wait_timeout(state, timeout)
                        .map_err(|_| {
                            Error::new(1, "InternalError", "replica set state is poisoned")
                        })?
                        .0;
                }
            }
        }
        if !command.contains_key("helloOk") {
            reply.remove("helloOk");
        }
        reply.insert("topologyVersion", self.version(&state));
        reply.insert("localTime", DateTime::now());
        let field = if name == "hello" {
            "isWritablePrimary"
        } else {
            reply.remove("isWritablePrimary");
            "ismaster"
        };
        if routed {
            reply.remove("readOnly");
            reply.insert(field, true);
            reply.insert("msg", "isdbgrid");
            return Ok(());
        }
        reply.insert(field, state.member.is_some() && state.role.writable());
        if self.config_server {
            reply.insert("configsvr", 2);
        }
        reply.insert(
            "secondary",
            state.member.is_some() && state.role.secondary(),
        );
        let Some(primary) = state.member.as_ref() else {
            reply.insert("info", "Does not have a valid replica set config");
            reply.insert("isreplicaset", true);
            return Ok(());
        };
        let mut bytes = [0u8; 12];
        bytes[..4].copy_from_slice(&i32::MAX.to_be_bytes());
        bytes[4..].copy_from_slice(&i64::from(primary.term).to_be_bytes());
        let stamp = self.last();
        let op = primary.op_time(stamp);
        reply.extend(doc!{
            "hosts":[&primary.host],"setName":&self.name,"setVersion":primary.version,
            "me":&primary.host,
            "lastWrite":{"opTime":&op,"lastWriteDate":date(stamp),"majorityOpTime":&op,"majorityWriteDate":date(stamp)}
        });
        if let Some(peers) = &self.peers {
            reply.insert("hosts", peers.hosts.clone());
            if let Some(host) = state
                .group
                .leader
                .and_then(|id| peers.hosts.get(id as usize))
            {
                reply.insert("primary", host);
            }
        }
        if state.role.writable() {
            reply.insert("primary", &primary.host);
            reply.insert("electionId", ObjectId::from_bytes(bytes));
        }
        let tags = primary.config.get_array("members").ok().and_then(|v| {
            v.get(self.local_index())?
                .as_document()?
                .get_document("tags")
                .ok()
        });
        if let Some(tags) = tags.filter(|t| !t.is_empty()) {
            reply.insert("tags", tags);
        }
        Ok(())
    }

    pub(crate) fn append_times(
        &self,
        reply: &mut Document,
        write: bool,
        forwarded: Option<Timestamp>,
    ) {
        // A secondary reports the primary's operation time even if local
        // application is paused. Future causal reads still wait on last().
        let mut stamp = self.last();
        if let Some(remote) = forwarded {
            self.clock.observe(remote);
            stamp = stamp.max(remote);
        }
        if stamp.time == 0 {
            return;
        }
        if matches!(reply.get_i32("code"), Ok(10107 | 13435 | 13436 | 189)) {
            if let Ok(state) = self.lock() {
                reply.insert("topologyVersion", self.version(&state));
            }
        }
        if !self.writable_primary() && self.lock().is_ok_and(|state| state.role.state() == 3) {
            return;
        }
        if write
            && !reply.contains_key("opTime")
            && (reply.get_f64("ok") == Ok(1.0) || reply.get_i32("ok") == Ok(1))
        {
            if let Ok(state) = self.lock() {
                if let Some(primary) = &state.member {
                    reply.insert("opTime", primary.op_time(stamp));
                }
            }
        }
        // Logical time can lead the last locally applied operation.
        let signature =
            doc! {"hash":Binary{subtype:BinarySubtype::Generic,bytes:vec![0;20]},"keyId":0_i64};
        reply.insert(
            "$clusterTime",
            doc! {"clusterTime":self.logical_time(),"signature":signature},
        );
        reply.insert("operationTime", stamp);
    }

    pub(crate) fn unavailable(&self, write: bool) -> Document {
        let mut error = if write {
            Error::new(10107, "NotWritablePrimary", "not primary")
        } else {
            Error::new(
                13436,
                "NotPrimaryOrSecondary",
                "node is not in primary or recovering state",
            )
        }
        .response();
        if let Ok(state) = self.lock() {
            error.insert("topologyVersion", self.version(&state));
        }
        error
    }

    pub(super) fn status(
        &self,
        store: &Store,
        p: &Member,
        role: Role,
        leader: Option<u16>,
    ) -> Result<Document> {
        let (source, source_id) = self
            .peers
            .as_ref()
            .filter(|_| role.state() != 1)
            .and_then(|peers| peers.upstream(peers.local, leader))
            .unwrap_or(("", -1));
        let voters = self.voters() as i32;
        let majority = voters / 2 + 1;
        let stamp = self.last();
        let op = p.op_time(stamp);
        let wall = date(stamp);
        let elected = date(p.election);
        let previous = doc! {"ts":p.previous,"t":i64::from(p.term)-1};
        let settings = p.settings();
        let heartbeat = i64::from(settings.get_i32("heartbeatIntervalMillis").unwrap_or(2000));
        let timeout = i64::from(settings.get_i32("electionTimeoutMillis").unwrap_or(10000));
        let times = doc! {"lastCommittedOpTime":&op,"lastCommittedWallTime":wall,
        "readConcernMajorityOpTime":&op,"appliedOpTime":&op,"durableOpTime":&op,
        "writtenOpTime":&op,"lastAppliedWallTime":wall,"lastDurableWallTime":wall,"lastWrittenWallTime":wall};
        let election = doc! {"lastElectionReason":p.election_reason,"lastElectionDate":elected,
        "electionTerm":i64::from(p.term),"lastCommittedOpTimeAtElection":&previous,"lastSeenWrittenOpTimeAtElection":&previous,
        "lastSeenOpTimeAtElection":previous,"numVotesNeeded":majority,"priorityAtElection":p.priority,
        "electionTimeoutMillis":timeout,"newTermStartDate":elected};
        let mut member = doc! {"_id":p.member,"name":&p.host,"health":1.0,"state":role.state(),"stateStr":role.name(),
        "uptime":self.started.elapsed().as_secs().min(i32::MAX as u64) as i32,
        "optime":&op,"optimeDate":wall,"optimeWritten":op,"optimeWrittenDate":wall,
        "lastAppliedWallTime":wall,"lastDurableWallTime":wall,"lastWrittenWallTime":wall,
        "syncSourceHost":source,"syncSourceId":source_id,"infoMessage":"","electionTime":p.election,
        "electionDate":elected,"configVersion":p.version,"configTerm":p.term,
        "self":true,"lastHeartbeatMessage":""};
        if role.state() != 1 {
            member.remove("electionTime");
            member.remove("electionDate");
            if self.peers.is_none() {
                member.insert("infoMessage", "Could not find member to sync from");
            }
        }
        if let Role::Secondary {
            maintenance: count @ 1..,
            ..
        } = role
        {
            member.insert("maintenanceMode", crate::capped::number(i64::from(count)));
        }
        let mut members = vec![member];
        if let (Some(peers), Some(group)) = (&self.peers, store.group()) {
            let reports = group.peers(Duration::from_millis(700))?;
            let local = group.status().applied;
            for (id, host) in peers.hosts.iter().enumerate() {
                if id == self.local_index() {
                    continue;
                }
                let peer = reports.iter().find(|r| usize::from(r.node) == id);
                let (health, state, name, message) = match peer {
                    None => (
                        0.0,
                        8,
                        "(not reachable/healthy)",
                        format!("Error connecting to {host}"),
                    ),
                    Some(r) if r.is_leader => (1.0, 1, "PRIMARY", String::new()),
                    Some(r) if r.recovering => (1.0, 3, "RECOVERING", String::new()),
                    Some(r) if r.applied.index == 0 => (1.0, 5, "STARTUP2", String::new()),
                    Some(_) => (1.0, 2, "SECONDARY", String::new()),
                };
                let (remote_source, remote_id) = peer
                    .filter(|r| !r.is_leader)
                    .and_then(|r| peers.upstream(r.node, r.leader))
                    .unwrap_or(("", -1));
                let mut remote = doc! {"_id":id as i32,"name":host,"health":health,"state":state,
                "stateStr":name,"lastHeartbeat":DateTime::now(),"lastHeartbeatMessage":message,
                "infoMessage":"","syncSourceHost":remote_source,"syncSourceId":remote_id};
                // Only equal applied prefixes establish the remote MongoDB
                // timestamp. Do not substitute the local opTime for a lagging peer.
                if peer.is_some_and(|r| r.applied == local) {
                    let at = p.op_time(stamp);
                    remote.extend(doc!{"optime":&at,"optimeDate":wall,"optimeDurable":&at,
                        "optimeDurableDate":wall,"optimeWritten":at,"optimeWrittenDate":wall,
                        "lastAppliedWallTime":wall,"lastDurableWallTime":wall,"lastWrittenWallTime":wall,
                        "configVersion":p.version,"configTerm":p.term});
                }
                members.push(remote);
            }
            members.sort_by_key(|m| m.get_i32("_id").unwrap_or_default());
        }
        let mut status = doc! {"set":&self.name,"date":DateTime::now(),"myState":role.state(),"term":i64::from(p.term),
        "syncSourceHost":source,"syncSourceId":source_id,"heartbeatIntervalMillis":heartbeat,
        "majorityVoteCount":majority,"writeMajorityCount":majority,"votingMembersCount":voters,"writableVotingMembersCount":voters,
        "optimes":times,"lastStableRecoveryTimestamp":stamp,"electionCandidateMetrics":election,
        "members":members,"ok":1.0};
        if role.state() != 1 {
            status.remove("electionCandidateMetrics");
        }
        Ok(status)
    }
}
