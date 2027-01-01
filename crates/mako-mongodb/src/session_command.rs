//! Typed session lists precede help and session initialization; the legacy
//! start/cache-refresh commands accept an unused command parameter.
use crate::{
    command,
    ddl_request::{field, missing, wrong_type},
    error::{Error, Result},
    read_metadata,
    session::{Id, Metadata},
    session_targets::Targets,
};
use bson::{doc, Bson, Document};
use std::{collections::BTreeSet, time::Instant};

pub(crate) struct Request {
    pub ids: BTreeSet<Id>,
    targets: Option<Targets>,
    pub help: bool,
    pub deadline: Option<Instant>,
}

impl Request {
    pub fn resolve_roles(
        &mut self,
        store: &crate::storage::Store,
        worker: &mut crate::storage::Worker,
    ) -> Result<()> {
        if let Some(targets) = &mut self.targets {
            targets.resolve_roles(store, worker)?;
        }
        Ok(())
    }

    pub fn kills(&self, id: &Id) -> bool {
        match &self.targets {
            Some(targets) => targets.matches(id),
            None if self.ids.is_empty() => crate::authorization::access::own_session(id.uid()),
            None => self.ids.contains(id),
        }
    }

    pub fn parse(command: &Document, name: &str) -> Result<Self> {
        let metadata = Metadata::parse(command)?;
        if let Some(value) = command.get("readConcern") {
            if !matches!(value, Bson::Null | Bson::Undefined | Bson::Document(_)) {
                return Err(wrong_type("request.readConcern", value, "object"));
            }
        }
        crate::request_metadata::api(command)?;
        command::validate_api(command)?;
        let typed = matches!(name, "endSessions" | "refreshSessions");
        if !typed && command.get_bool("apiStrict") == Ok(true) {
            return Err(Error::new(323,"APIStrictError",format!("Provided apiStrict:true, but the command {name} is not in API Version 1. Information on supported commands and migrations in API Version 1 can be found at https://dochub.mongodb.org/core/manual-versioned-api.")));
        }
        if let Some(value) = command.get("$readPreference") {
            read_metadata::read_preference(value)?;
        }
        let database = command.get_str("$db").map_err(|_| missing("$db"))?;
        let problem = if database.len() > 63 {
            Some(format!(
                "db name must be at most 63 characters, found: {}",
                database.len()
            ))
        } else if database.contains('.') {
            Some(format!(
                "'.' is an invalid character in a db name: {database}"
            ))
        } else if database.is_empty() || database.chars().any(|c| " /\\\"\0".contains(c)) {
            Some(format!("Invalid database name: '{database}'"))
        } else {
            None
        };
        if let Some(problem) = problem {
            return Err(Error::new(73, "InvalidNamespace", problem));
        }
        let mut ids = BTreeSet::new();
        let mut targets = None;
        if typed {
            for (key, value) in command {
                field(
                    name,
                    key,
                    &[name, "readConcern", "writeConcern", "help", "maxTimeMS"],
                )?;
                if key == name && !matches!(value, Bson::Null | Bson::Undefined) {
                    let array = value
                        .as_array()
                        .ok_or_else(|| wrong_type(&format!("{name}.{name}"), value, "array"))?;
                    let prefix = format!("{name}.{name}FromClient");
                    for (position, value) in array.iter().enumerate() {
                        if matches!(value, Bson::Null | Bson::Undefined) {
                            continue;
                        }
                        if !matches!(value, Bson::Document(_)) {
                            return Err(wrong_type(
                                &format!("{prefix}.{position}"),
                                value,
                                "object",
                            ));
                        }
                        let id = Id::parse_at(value, &prefix)?;
                        crate::authorization::access::check_session(id.uid())?;
                        ids.insert(id);
                    }
                }
            }
        }
        metadata.validate(name)?;
        let help = crate::distinct::help_requested(command)?;
        let deadline = if help {
            None
        } else {
            let deadline = read_metadata::deadline(command)?;
            read_metadata::read_concern(command, name)?;
            if command.contains_key("writeConcern") {
                return Err(Error::new(
                    72,
                    "InvalidOptions",
                    "Command does not support writeConcern",
                ));
            }
            if matches!(name, "killAllSessions" | "killAllSessionsByPattern") {
                let selected = Targets::parse(name, command.get(name))?;
                selected.validate_command()?;
                targets = Some(selected);
            }
            if name == "killSessions" {
                let prefix = "KillSessionsCmd.killSessions";
                let value = command
                    .get(name)
                    .filter(|value| !matches!(value, Bson::Null | Bson::Undefined))
                    .ok_or_else(|| missing(prefix))?;
                let array = value
                    .as_array()
                    .ok_or_else(|| wrong_type(prefix, value, "array"))?;
                for (position, value) in array.iter().enumerate() {
                    if matches!(value, Bson::Null | Bson::Undefined) {
                        continue;
                    }
                    if !matches!(value, Bson::Document(_)) {
                        return Err(wrong_type(&format!("{prefix}.{position}"), value, "object"));
                    }
                    let id = Id::parse_at(value, prefix)?;
                    crate::authorization::access::check_session(id.uid())?;
                    ids.insert(id);
                }
            }
            for id in &ids {
                id.validate_pair()?;
                if name == "killSessions" && id.is_child() {
                    return Err(Error::new(
                        72,
                        "InvalidOptions",
                        "Cannot kill a child session",
                    ));
                }
                if name == "endSessions" && id.is_child() {
                    return Err(Error::new(
                        72,
                        "InvalidOptions",
                        format!("Cannot specify a child session id {id}"),
                    ));
                }
            }
            deadline
        };
        Ok(Self {
            ids,
            targets,
            help,
            deadline,
        })
    }
}

pub(crate) fn help(name: &str) -> Document {
    let description = match name {
        "startSession" => "start a logical session",
        "endSessions" => "end a set of logical sessions",
        "refreshSessions" => "renew a set of logical sessions",
        "killSessions" => "kill a logical session and its operations",
        "killAllSessions" => "kill all logical sessions, for a user, and their operations",
        "killAllSessionsByPattern" => "kill logical sessions by pattern",
        "refreshLogicalSessionCacheNow" => {
            "force the logical session cache to refresh. Test command only."
        }
        _ => unreachable!(),
    };
    doc! {"help": format!("help for: {name} {description}"), "ok":1.0}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_patterns_require_explicit_owners_and_null_lists_do_not_widen_selection() {
        let parse = |patterns: Vec<Document>| {
            Request::parse(
                &doc! {"killAllSessionsByPattern":patterns,"$db":"admin"},
                "killAllSessionsByPattern",
            )
        };
        let selected = Id::new();
        let other = Id::new();
        let mut incomplete = other.to_document();
        incomplete.remove("uid");
        let complete = doc! {"lsid": selected.to_document()};
        let error = parse(vec![complete.clone(), doc! {"lsid":incomplete}])
            .err()
            .unwrap();
        assert_eq!(error.code, 40414);
        for key in ["users", "roles"] {
            let empty = doc! {key:Bson::Null};
            assert!(!parse(vec![empty.clone()]).unwrap().kills(&selected));
            let request = parse(vec![empty, complete.clone()]).unwrap();
            assert!(request.kills(&selected));
            assert!(!request.kills(&other));
        }
    }

    fn unhex(value: &str) -> Vec<u8> {
        value
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }
    #[test]
    fn kill_all_sessions_reference() {
        let mut differences = Vec::new();
        let lines = include_str!("../tests/fixtures/kill_all_sessions.tsv").lines();
        assert_eq!(lines.clone().count(), 308);
        for (i, line) in lines.enumerate() {
            let (command, expected) = line.split_once('\t').unwrap();
            let command = crate::codec::decode(&unhex(command)).unwrap();
            let name = command.keys().next().unwrap().as_str().unwrap();
            let reply = match Request::parse(&command, name) {
                Ok(request) if request.help => help(name),
                Ok(_) => doc! {"ok":1.0},
                Err(error) => error.response(),
            };
            if crate::codec::encode(&reply).unwrap() != unhex(expected) {
                differences.push(format!("{i}: {reply:?}"));
            }
        }
        assert!(
            differences.is_empty(),
            "{} differences: {:?}",
            differences.len(),
            &differences[..differences.len().min(6)]
        );
    }

    #[test]
    fn captured_lifecycle_validation_preserves_full_errors() {
        let mut count = 0;
        for line in concat!(
            include_str!("../tests/fixtures/session_lifecycle.tsv"),
            include_str!("../tests/fixtures/session_kill.tsv")
        )
        .lines()
        .filter(|line| !line.starts_with('#'))
        {
            let (command, expected) = line.split_once('\t').unwrap();
            let command = crate::codec::decode(&unhex(command)).unwrap();
            let name = command
                .keys()
                .next()
                .unwrap()
                .as_str()
                .expect("fixture command name");
            let actual = match Request::parse(&command, name) {
                Ok(_) => Document::new(),
                Err(error) => error.response(),
            };
            assert_eq!(
                crate::codec::encode(&actual).unwrap(),
                unhex(expected),
                "case {count}: {command:?}"
            );
            count += 1;
        }
        assert_eq!(count, 435);
    }
}
