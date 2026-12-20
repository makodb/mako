//! The member performs the write even if the requested acknowledgments are
//! impossible. Index builds instead validate their commit quorum up front.
use super::*;

fn insufficient(why: impl Into<String>) -> Error {
    Error::new(100, "UnsatisfiableWriteConcern", why)
}
fn quorum_error(why: &str) -> Error {
    Error::new(278, "UnsatisfiableCommitQuorum", why)
}

impl Primary {
    pub(super) fn pattern(&self, name: &str) -> Result<&Document> {
        self.settings()
            .get_document("getLastErrorModes")
            .and_then(|modes| modes.get_document(name))
            .map_err(|_| {
                Error::new(
                    79,
                    "UnknownReplWriteConcern",
                    format!(
                        "No write concern mode named '{name}' found in replica set configuration"
                    ),
                )
            })
    }

    fn satisfies(&self, pattern: &Document) -> Result<bool> {
        let tags = self
            .config
            .get_array("members")
            .ok()
            .and_then(|m| m.first()?.as_document()?.get_document("tags").ok())
            .ok_or_else(invalid_state)?;
        let mut satisfied = true;
        for (key, count) in pattern {
            if !tags.contains_key(key) {
                return Err(Error::new(
                    4,
                    "NoSuchKey",
                    format!("No replica set tag key {key} in config"),
                ));
            }
            satisfied &= count.as_i32().is_some_and(|n| n <= 1);
        }
        Ok(satisfied)
    }

    pub(super) fn check_write(&self, w: &Bson) -> Result<()> {
        let mode = match w {
            Bson::Int32(n) if *n > 1 => return Err(insufficient("Not enough data-bearing nodes")),
            Bson::Int32(_) => return Ok(()),
            Bson::Document(pattern) => {
                if self.satisfies(pattern)? {
                    return Ok(());
                }
                let parts = pattern
                    .iter()
                    .map(|(k, v)| format!(r#"("{k}", {})"#, v.as_i32().unwrap()))
                    .collect::<Vec<_>>();
                format!("{{{}}}", parts.join(", "))
            }
            Bson::String(name) if name == "majority" => return Ok(()),
            Bson::String(name) => {
                if self.satisfies(self.pattern(name)?)? {
                    return Ok(());
                }
                format!(r#""{name}""#)
            }
            _ => {
                return Err(Error::new(
                    79,
                    "UnknownReplWriteConcern",
                    "Invalid write concern mode",
                ))
            }
        };
        Err(insufficient(format!(
            r#"Not enough nodes match write concern mode "{mode}""#
        )))
    }
}

impl Node {
    fn concern_config(&self) -> Result<Arc<Primary>> {
        self.lock()?.primary.clone().ok_or_else(uninitialized)
    }

    pub(crate) fn index_quorum(
        &self,
        database: &str,
        requested: Option<&Bson>,
    ) -> Result<Option<Bson>> {
        if database == "local" {
            return if requested.is_some() {
                Err(Error::bad_value("commitQuorum is supported only for two phase index builds with commit quorum support enabled "))
            } else {
                Ok(None)
            };
        }
        let Some(value) = requested else {
            return Ok(Some("votingMembers".into()));
        };
        match value {
            Bson::Int32(0 | 1) => (),
            Bson::Int32(_) => {
                return Err(quorum_error(
                    "Not enough data-bearing nodes to satisfy commit quorum",
                ))
            }
            Bson::String(name) if matches!(name.as_str(), "majority" | "votingMembers") => (),
            Bson::String(name) => {
                let primary = self.concern_config()?;
                if !primary.satisfies(primary.pattern(name)?)? {
                    return Err(quorum_error("Commit quorum cannot be satisfied with the current replica set configuration"));
                }
            }
            _ => return Err(Error::bad_value("Invalid commit quorum")),
        }
        Ok(Some(value.clone()))
    }

    pub(crate) fn effective_write(&self, cmd: &Document) -> Result<Document> {
        self.defaults().write(cmd)
    }

    pub(crate) fn acknowledge(&self, name: &str, command: &Document, reply: &mut Document) {
        if command.get_bool("autocommit") == Ok(false)
            && !matches!(name, "commitTransaction" | "abortTransaction")
        {
            return;
        }
        if reply.contains_key("help") || !waits_for_write(name, command, reply) {
            return;
        }
        // A malformed write concern already failed the command's own parser.
        let Ok(concern) = self.effective_write(command) else {
            return;
        };
        let check = self
            .concern_config()
            .and_then(|primary| primary.check_write(&concern["w"]));
        if let Err(error) = check {
            let mut detail = error.response();
            detail.remove("ok");
            detail.insert("errInfo", doc! {"writeConcern":concern});
            reply.insert("writeConcernError", detail);
        }
    }
}

fn waits_for_write(name: &str, command: &Document, reply: &Document) -> bool {
    if reply.get_f64("ok") != Ok(1.0) {
        return matches!(
            (name, reply.get_i32("code")),
            ("commitTransaction" | "abortTransaction", Ok(251 | 256))
                | ("dropIndexes" | "collMod" | "drop", Ok(26 | 27))
                | ("createIndexes", Ok(85 | 86 | 11000))
                | ("create", Ok(48))
                | ("findAndModify" | "findandmodify", Ok(11000 | 121))
        );
    }
    match name {
        "aggregate" => command.get_array("pipeline").is_ok_and(|stages| {
            stages.iter().any(|v| {
                v.as_document()
                    .is_some_and(|stage| stage.contains_key("$merge") || stage.contains_key("$out"))
            })
        }),
        "appendOplogNote"
        | "insert"
        | "update"
        | "delete"
        | "bulkWrite"
        | "findAndModify"
        | "findandmodify"
        | "commitTransaction"
        | "abortTransaction"
        | "create"
        | "createIndexes"
        | "dropIndexes"
        | "drop"
        | "dropDatabase"
        | "collMod"
        | "renameCollection"
        | "applyOps"
        | "convertToCapped"
        | "cloneCollectionAsCapped"
        | "createUser"
        | "updateUser"
        | "dropUser"
        | "dropAllUsersFromDatabase"
        | "grantRolesToUser"
        | "revokeRolesFromUser"
        | "createRole"
        | "updateRole"
        | "dropRole"
        | "dropAllRolesFromDatabase"
        | "grantRolesToRole"
        | "revokeRolesFromRole"
        | "grantPrivilegesToRole"
        | "revokePrivilegesFromRole" => true,
        _ => false,
    }
}
