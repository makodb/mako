//! Discovery and logical time for a local replica set member.
use super::*;
use crate::ddl_request::{missing, wrong_type};
use bson::{spec::BinarySubtype, Binary};

fn date(ts: Timestamp) -> DateTime {
    DateTime::from_millis(i64::from(ts.time) * 1000)
}

fn awaitable(command: &Document, name: &str) -> Result<Option<(ObjectId, i64, Duration)>> {
    let version = command.get("topologyVersion");
    let wait = command.get("maxAwaitTimeMS");
    let value = match (version, wait) {
        (None, None) => return Ok(None),
        (Some(value), _) => value,
        _ => {
            return Err(Error::new(
                31368,
                "Location31368",
                "A request with 'maxAwaitTimeMS' must include a 'topologyVersion'",
            ))
        }
    };
    let path = format!("{name}.topologyVersion");
    let spec = value
        .as_document()
        .ok_or_else(|| wrong_type(&path, value, "object"))?;
    for key in spec.keys() {
        if key != "counter" && key != "processId" {
            return Err(crate::ddl_request::unknown(&path, key));
        }
    }
    let process = match spec.get("processId") {
        Some(Bson::ObjectId(id)) => *id,
        Some(v) => return Err(wrong_type(&format!("{path}.processId"), v, "objectId")),
        None => return Err(missing(&format!("{path}.processId"))),
    };
    let counter = match spec.get("counter") {
        Some(Bson::Int64(n)) => *n,
        Some(v) => return Err(wrong_type(&format!("{path}.counter"), v, "long")),
        None => return Err(missing(&format!("{path}.counter"))),
    };
    if counter < 0 {
        return Err(Error::new(
            31372,
            "Location31372",
            "topologyVersion must have a non-negative counter",
        ));
    }
    let Some(wait) = wait else {
        return Err(Error::new(
            31368,
            "Location31368",
            "A request with a 'topologyVersion' must include 'maxAwaitTimeMS'",
        ));
    };
    let ms = crate::key::numeric_i64(wait)?
        .ok_or_else(|| wrong_type(&format!("{name}.maxAwaitTimeMS"), wait, "long"))?;
    let ms = u64::try_from(ms).map_err(|_| {
        Error::bad_value(format!(
            "BSON field 'maxAwaitTimeMS' value must be >= 0, actual value '{ms}'"
        ))
    })?;
    Ok(Some((process, counter, Duration::from_millis(ms))))
}

impl Node {
    fn version(&self, state: &Topology) -> Document {
        doc! {"processId":self.process,"counter":state.counter}
    }

    pub(crate) fn hello(&self, command: &Document, name: &str, reply: &mut Document) -> Result<()> {
        let mut state = self.lock()?;
        if let Some((process, counter, wait)) = awaitable(command, name)? {
            if self.process == process {
                if counter > state.counter {
                    return Err(Error::new(31382,"Location31382",format!(
                        "Received a topology version with counter: {counter} which is greater than the server topology version counter: {}",state.counter)));
                }
                let start = Instant::now();
                while counter == state.counter && start.elapsed() < wait {
                    crate::session_cache::check_interrupt()?;
                    let timeout = wait
                        .saturating_sub(start.elapsed())
                        .min(Duration::from_millis(200));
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
        let field = if name == "hello" {
            "isWritablePrimary"
        } else {
            reply.remove("isWritablePrimary");
            "ismaster"
        };
        reply.insert(field, state.member.is_some() && state.role.writable());
        reply.insert("secondary", state.role.secondary());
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
        if state.role.writable() {
            reply.insert("primary", &primary.host);
            reply.insert("electionId", ObjectId::from_bytes(bytes));
        }
        let tags = primary
            .config
            .get_array("members")
            .ok()
            .and_then(|v| v.first()?.as_document()?.get_document("tags").ok());
        if let Some(tags) = tags.filter(|t| !t.is_empty()) {
            reply.insert("tags", tags);
        }
        Ok(())
    }

    pub(crate) fn append_times(&self, reply: &mut Document, write: bool) {
        let stamp = self.last();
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
        // The single-member profile does not trust or advance to a supplied
        // client timestamp. Return only the member's own durable watermark.
        let signature =
            doc! {"hash":Binary{subtype:BinarySubtype::Generic,bytes:vec![0;20]},"keyId":0_i64};
        reply.insert(
            "$clusterTime",
            doc! {"clusterTime":stamp,"signature":signature},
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

    pub(super) fn status(&self, p: &Member, role: Role) -> Document {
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
        "lastSeenOpTimeAtElection":previous,"numVotesNeeded":1,"priorityAtElection":p.priority,
        "electionTimeoutMillis":timeout,"newTermStartDate":elected};
        let mut member = doc! {"_id":p.member,"name":&p.host,"health":1.0,"state":role.state(),"stateStr":role.name(),
        "uptime":self.started.elapsed().as_secs().min(i32::MAX as u64) as i32,
        "optime":&op,"optimeDate":wall,"optimeWritten":op,"optimeWrittenDate":wall,
        "lastAppliedWallTime":wall,"lastDurableWallTime":wall,"lastWrittenWallTime":wall,
        "syncSourceHost":"","syncSourceId":-1,"infoMessage":"","electionTime":p.election,
        "electionDate":elected,"configVersion":p.version,"configTerm":p.term,
        "self":true,"lastHeartbeatMessage":""};
        if role.state() != 1 {
            member.remove("electionTime");
            member.remove("electionDate");
            member.insert("infoMessage", "Could not find member to sync from");
        }
        if let Role::Secondary {
            maintenance: count @ 1..,
            ..
        } = role
        {
            member.insert("maintenanceMode", crate::capped::number(i64::from(count)));
        }
        let mut status = doc! {"set":&self.name,"date":DateTime::now(),"myState":role.state(),"term":i64::from(p.term),
        "syncSourceHost":"","syncSourceId":-1,"heartbeatIntervalMillis":heartbeat,
        "majorityVoteCount":1,"writeMajorityCount":1,"votingMembersCount":1,"writableVotingMembersCount":1,
        "optimes":times,"lastStableRecoveryTimestamp":stamp,"electionCandidateMetrics":election,
        "members":[member],"ok":1.0};
        if role.state() != 1 {
            status.remove("electionCandidateMetrics");
        }
        status
    }
}
