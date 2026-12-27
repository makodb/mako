//! Validate a local voting member before changing local.system.replset.
//! Peer transport and joint elections need the replicated backend.
use super::*;

fn invalid(message: impl Into<String>) -> Error {
    Error::new(93, "InvalidReplicaSetConfig", message)
}

fn required<'a>(doc: &'a Document, kind: &str, field: &str) -> Result<&'a Bson> {
    doc.get(field).ok_or_else(|| {
        invalid(format!(
            "BSON field '{kind}.{field}' is missing but a required field"
        ))
    })
}
fn mismatch(field: &str, value: &Bson, expected: &str) -> Error {
    invalid(format!(
        "BSON field '{field}' is the wrong type '{}', expected type '{expected}'",
        crate::command::bson_type_name(value)
    ))
}
fn number(doc: &Document, field: &str, default: i32, lo: i32, hi: i32) -> Result<i32> {
    let Some(value) = doc.get(field) else {
        return Ok(default);
    };
    let value = crate::key::numeric_i64(value)?.ok_or_else(|| {
        invalid(format!(
            "Expected a number, got value of type {} for field {field}",
            crate::command::bson_type_name(value)
        ))
    })?;
    if value < i64::from(lo) || value > i64::from(hi) {
        let bound = if value < i64::from(lo) {
            if lo == 1 && field == "version" {
                "> 0".to_owned()
            } else {
                format!(">= {lo}")
            }
        } else {
            format!("<= {hi}")
        };
        return Err(invalid(format!(
            "BSON field '{field}' value must be {bound}, actual value '{value}'"
        )));
    }
    Ok(value as i32)
}

fn boolean(doc: &Document, kind: &str, field: &str, default: bool) -> Result<bool> {
    match doc.get(field) {
        None => Ok(default),
        Some(Bson::Boolean(value)) => Ok(*value),
        Some(value) => crate::key::numeric_i64(value)?
            .map(|v| v != 0)
            .ok_or_else(|| mismatch(&format!("{kind}.{field}"), value, "bool")),
    }
}

fn reject_unknown(doc: &Document, kind: &str, keys: &[&str]) -> Result<()> {
    for key in doc.keys() {
        if !key.as_str().is_some_and(|key| keys.contains(&key)) {
            return Err(invalid(format!(
                "BSON field '{kind}.{key}' is an unknown field."
            )));
        }
    }
    Ok(())
}

fn member(input: &Document) -> Result<Document> {
    reject_unknown(
        input,
        "MemberConfig",
        &[
            "_id",
            "host",
            "arbiterOnly",
            "buildIndexes",
            "hidden",
            "priority",
            "tags",
            "secondaryDelaySecs",
            "votes",
            "horizons",
        ],
    )?;
    required(input, "MemberConfig", "_id")?;
    let id = number(input, "_id", 0, i32::MIN, i32::MAX)?;
    if id < 0 {
        return Err(invalid(format!(
            "_id field value of {id} can't be a negative number"
        )));
    }
    let host = required(input, "MemberConfig", "host")?;
    let mut host = host
        .as_str()
        .ok_or_else(|| mismatch("MemberConfig.host", host, "string"))?
        .trim()
        .to_owned();
    if !host.contains(':') {
        host.push_str(":27017");
    }
    let votes = number(input, "votes", 1, 0, 1)?;
    let delay = number(input, "secondaryDelaySecs", 0, 0, i32::MAX)?;
    let priority = match input.get("priority") {
        Some(Bson::Double(v)) if v.is_finite() && (0.0..=1000.0).contains(v) => *v,
        _ => f64::from(number(input, "priority", 1, 0, 1000)?),
    };
    let arbiter = boolean(input, "MemberConfig", "arbiterOnly", false)?;
    let hidden = boolean(input, "MemberConfig", "hidden", false)?;
    let indexes = boolean(input, "MemberConfig", "buildIndexes", true)?;
    if priority > 0.0 {
        for (test, message) in [
            (votes == 0, "priority must be 0 when non-voting (votes:0)"),
            (hidden, "priority must be 0 when hidden=true"),
            (!indexes, "priority must be 0 when buildIndexes=false"),
            (
                delay != 0,
                "priority must be 0 when secondaryDelaySecs is used",
            ),
        ] {
            if test {
                return Err(invalid(message));
            }
        }
    }
    if input.contains_key("horizons") {
        return Err(Error::unsupported(
            "replica set split horizons are not implemented",
        ));
    }
    let tags = match input.get("tags") {
        None => Document::new(),
        Some(Bson::Document(tags)) if tags.values().all(|v| v.as_str().is_some()) => tags.clone(),
        Some(value) => return Err(mismatch("MemberConfig.tags", value, "object")),
    };
    Ok(
        doc! {"_id":id,"host":host,"arbiterOnly":arbiter,"buildIndexes":indexes,"hidden":hidden,
        "priority":priority,"tags":tags,"secondaryDelaySecs":i64::from(delay),"votes":votes},
    )
}

fn modes(value: Option<&Bson>, tags: &Document) -> Result<Document> {
    let Some(value) = value else {
        return Ok(Document::new());
    };
    let type_name = crate::command::bson_type_name;
    let modes = value.as_document().ok_or_else(|| {
        invalid(format!(
            "Expected getLastErrorModes to be an Object, it actually had type {}",
            type_name(value)
        ))
    })?;
    let mut normalized = Document::new();
    for (name, mode) in modes {
        let pattern = mode.as_document().ok_or_else(|| {
            invalid(format!(
                "Expected getLastErrorModes.{name} to be an Object, not {}",
                type_name(mode)
            ))
        })?;
        let mut counts = Document::new();
        for (key, count) in pattern {
            let n = crate::key::numeric_i32(count)?.ok_or_else(|| {
                invalid(format!(
                    "Expected getLastErrorModes.{name}.{key} to be a number, not {}",
                    type_name(count)
                ))
            })?;
            if n <= 0 {
                return Err(invalid(format!(
                    "Value of getLastErrorModes.{name}.{key} must be positive, but found {n}"
                )));
            }
            if !tags.contains_key(key) {
                return Err(invalid(format!("No replica set tag key {key} in config")));
            }
            counts.insert(key.clone(), n);
        }
        normalized.insert(name.clone(), counts);
    }
    Ok(normalized)
}

fn settings(input: &Document, id: ObjectId, tags: &Document) -> Result<Document> {
    let empty = Document::new();
    let options = match input.get("settings") {
        None => &empty,
        Some(Bson::Document(d)) => d,
        Some(other) => return Err(mismatch("ReplSetConfig.settings", other, "object")),
    };
    let defaults = doc! {"w":1,"wtimeout":0};
    if let Some(value) = options.get("getLastErrorDefaults") {
        if value.as_document() != Some(&defaults) {
            return Err(Error::new(20,"IllegalOperation","Customized getLastErrorDefaults is deprecated. Use setDefaultRWConcern to set a cluster-wide default writeConcern."));
        }
    }
    let modes = modes(options.get("getLastErrorModes"), tags)?;
    let mut settings =
        doc! {"chainingAllowed":boolean(options,"ReplSetConfig.settings","chainingAllowed",true)?};
    for (field, default, min) in [
        ("heartbeatIntervalMillis", 2000, 1),
        ("heartbeatTimeoutSecs", 10, 1),
        ("electionTimeoutMillis", 10000, 1),
        ("catchUpTimeoutMillis", -1, -1),
        ("catchUpTakeoverDelayMillis", 30000, -1),
    ] {
        settings.insert(field, number(options, field, default, min, i32::MAX)?);
    }
    settings
        .extend(doc! {"getLastErrorModes":modes,"getLastErrorDefaults":defaults,"replicaSetId":id});
    Ok(settings)
}

impl Node {
    pub(super) fn default_config(&self) -> Document {
        let members = match &self.peers {
            None => vec![doc! {"_id":0,"host":self.address.to_string()}],
            Some(peers) => peers
                .hosts
                .iter()
                .enumerate()
                .map(|(id, host)| doc! {"_id":id as i32,"host":host})
                .collect(),
        };
        let mut config = doc! {"_id":&self.name,"members":members};
        if self.config_server {
            config.insert("configsvr", true);
        }
        config
    }

    pub(super) fn parse_config(
        &self,
        input: &Document,
        previous: Option<&Member>,
    ) -> Result<Document> {
        reject_unknown(
            input,
            "ReplSetConfig",
            &[
                "_id",
                "members",
                "version",
                "term",
                "protocolVersion",
                "configsvr",
                "writeConcernMajorityJournalDefault",
                "settings",
            ],
        )?;
        let id = required(input, "ReplSetConfig", "_id")?;
        let name = id
            .as_str()
            .ok_or_else(|| mismatch("ReplSetConfig._id", id, "string"))?;
        if name != self.name {
            return Err(invalid(format!("Rejecting initiate with a set name that differs from command line set name, initiate set name: {name}, command line set name: {}",self.name)));
        }
        if previous.is_some() {
            required(input, "ReplSetConfig", "version")?;
        }
        let version = number(input, "version", 1, 1, i32::MAX)?;
        if previous.is_none() && version != 1 {
            return Err(invalid(format!("Configuration used to initiate a replica set must  have version 1, but found {version}")));
        }
        number(input, "protocolVersion", 1, 1, 1)?;
        if boolean(input, "ReplSetConfig", "configsvr", self.config_server)? != self.config_server {
            if self.config_server {
                return Err(invalid("config server replica sets require configsvr:true"));
            }
            return Err(invalid(
                "Nodes being used for config servers must be started with the --configsvr flag",
            ));
        }
        let members = required(input, "ReplSetConfig", "members")?;
        let members = members
            .as_array()
            .ok_or_else(|| mismatch("ReplSetConfig.members", members, "array"))?;
        if members.is_empty() || members.len() > 50 {
            return Err(invalid(format!("Replica set configuration contains {} members, but must have at least 1 and no more than  50",members.len())));
        }
        if members.len() != self.voters() {
            return Err(Error::unsupported(if self.peers.is_some() {
                "The number of voters is fixed by --makoRaftPeers"
            } else {
                "This backend supports a single voting replica set member"
            }));
        }
        let mut voters = Vec::with_capacity(members.len());
        for (index, value) in members.iter().enumerate() {
            let spec = value.as_document().ok_or_else(|| {
                mismatch(&format!("ReplSetConfig.members.{index}"), value, "object")
            })?;
            let member = member(spec).map_err(|err| {
                if err.code != 93 {
                    return err;
                }
                let mut text = b"member: ".to_vec();
                if let Err(e) = crate::bson_diagnostic::document(&mut text, spec) {
                    return e;
                }
                text.extend_from_slice(b" :: caused by :: ");
                text.extend_from_slice(&err.message);
                Error::from_bytes(93, "InvalidReplicaSetConfig", text)
            })?;

            if member.get_bool("arbiterOnly") == Ok(true) || member.get_f64("priority") == Ok(0.0) {
                return Err(invalid("Replica set configuration must contain at least one non-arbiter member with priority > 0"));
            }
            if let Some(peers) = &self.peers {
                if member.get_i32("_id") != Ok(index as i32)
                    || member.get_str("host") != Ok(peers.hosts[index].as_str())
                    || member.get_f64("priority") != Ok(1.0)
                {
                    return Err(invalid("Mako Raft requires the configured voter order, addresses and equal priority"));
                }
            }
            voters.push(member);
        }
        let member = &voters[self.local_index()];
        self.check_host(
            member.get_str("host").unwrap(),
            version,
            previous.map_or(0, |p| p.term),
        )?;
        let requested = input
            .get_document("settings")
            .ok()
            .and_then(|s| s.get("replicaSetId"));
        if previous.is_none() && requested.is_some() {
            return Err(invalid("replica set configuration cannot contain 'replicaSetId' field when called from replSetInitiate"));
        }
        let id = previous.map_or_else(ObjectId::new, |p| p.set_id);
        if requested.is_some_and(|v| v != &Bson::ObjectId(id)) {
            return Err(Error::new(
                103,
                "NewReplicaSetConfigurationIncompatible",
                "new and old configurations differ in replica set ID",
            ));
        }
        let mut known_tags = Document::new();
        for voter in &voters {
            for key in voter
                .get_document("tags")
                .expect("normalized member")
                .keys()
            {
                known_tags.insert(key.clone(), true);
            }
        }
        let settings = settings(input, id, &known_tags)?;
        let journal = boolean(
            input,
            "ReplSetConfig",
            "writeConcernMajorityJournalDefault",
            true,
        )?;
        let mut config = doc! {"_id":name,"version":version,"term":previous.map_or(1,|p|p.term),"members":voters,
        "protocolVersion":1_i64,"writeConcernMajorityJournalDefault":journal,"settings":settings};
        if self.config_server {
            config.insert("configsvr", true);
        }
        Ok(config)
    }

    pub(super) fn check_host(&self, host: &str, version: i32, term: i32) -> Result<()> {
        let local = host.rsplit_once(':').is_some_and(|(address, port)| {
            let ip = address
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .ok();
            port.parse::<u16>() == Ok(self.address.port())
                && (ip == Some(self.address.ip())
                    || (self.address.ip().is_loopback() || self.address.ip().is_unspecified())
                        && (address.eq_ignore_ascii_case("localhost")
                            || ip.is_some_and(|ip| ip.is_loopback())))
        });
        if local {
            Ok(())
        } else {
            Err(invalid(format!(
            "No host described in new configuration with {{version: {version}, term: {term}}} for replica set {} maps to this node",self.name)))
        }
    }
}
