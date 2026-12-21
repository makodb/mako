//! The member performs the write even if the requested acknowledgments are
//! impossible. Index builds instead validate their commit quorum up front.
use super::*;

fn insufficient(why: impl Into<String>) -> Error {
    Error::new(100, "UnsatisfiableWriteConcern", why)
}
fn quorum_error(why: &str) -> Error {
    Error::new(278, "UnsatisfiableCommitQuorum", why)
}

impl Member {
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

    fn satisfies(&self, pattern: &Document, included: impl Fn(usize) -> bool) -> Result<bool> {
        let voters = self
            .config
            .get_array("members")
            .map_err(|_| invalid_state())?;
        let mut satisfied = true;
        for (key, count) in pattern {
            let mut known = false;
            let mut values = std::collections::BTreeSet::new();
            for (index, voter) in voters.iter().enumerate() {
                let tags = voter
                    .as_document()
                    .and_then(|d| d.get_document("tags").ok())
                    .ok_or_else(invalid_state)?;
                if let Some(value) = tags.get(key).and_then(Bson::as_str) {
                    known = true;
                    if included(index) {
                        values.insert(value);
                    }
                }
            }
            if !known {
                return Err(Error::new(
                    4,
                    "NoSuchKey",
                    format!("No replica set tag key {key} in config"),
                ));
            }
            satisfied &= count.as_i32().is_some_and(|n| n <= values.len() as i32);
        }
        Ok(satisfied)
    }

    fn check_write<'a>(&'a self, w: &'a Bson) -> Result<Option<&'a Document>> {
        let mode = match w {
            Bson::Int32(n) if *n > 1 => {
                let voters = self
                    .config
                    .get_array("members")
                    .map_err(|_| invalid_state())?
                    .len();
                if *n as usize > voters {
                    return Err(insufficient("Not enough data-bearing nodes"));
                }
                return Ok(None);
            }
            Bson::Int32(_) => return Ok(None),
            Bson::Document(pattern) => {
                if self.satisfies(pattern, |_| true)? {
                    return Ok(Some(pattern));
                }
                let parts = pattern
                    .iter()
                    .map(|(k, v)| format!(r#"("{k}", {})"#, v.as_i32().unwrap()))
                    .collect::<Vec<_>>();
                format!("{{{}}}", parts.join(", "))
            }
            Bson::String(name) if name == "majority" => return Ok(None),
            Bson::String(name) => {
                let pattern = self.pattern(name)?;
                if self.satisfies(pattern, |_| true)? {
                    return Ok(Some(pattern));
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
    fn concern_config(&self) -> Result<Arc<Member>> {
        self.lock()?.member.clone().ok_or_else(uninitialized)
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
            Bson::Int32(n) if *n >= 0 && *n as usize <= self.voters() => (),
            Bson::Int32(_) => {
                return Err(quorum_error(
                    "Not enough data-bearing nodes to satisfy commit quorum",
                ))
            }
            Bson::String(name) if matches!(name.as_str(), "majority" | "votingMembers") => (),
            Bson::String(name) => {
                let primary = self.concern_config()?;
                if !primary.satisfies(primary.pattern(name)?, |_| true)? {
                    return Err(quorum_error("Commit quorum cannot be satisfied with the current replica set configuration"));
                }
            }
            _ => return Err(Error::bad_value("Invalid commit quorum")),
        }
        Ok(Some(value.clone()))
    }

    /// A replicated scan installs its index keys and progress atomically
    /// on each voter. A vote therefore requires application through the
    /// last scan batch. Do one bounded observation outside the write gate.
    pub(crate) fn index_votes_ready(
        &self,
        store: &Store,
        quorum: &Bson,
        position: &mut Option<u64>,
    ) -> Result<bool> {
        crate::operation::check_wait()?;
        self.check_writable_term()?;
        let Some(group) = store.group() else {
            return Ok(true);
        };
        let member = self.concern_config()?;
        let status = group.status();
        if !status.is_leader || status.term != member.term as u64 {
            return Err(Error::new(
                189,
                "PrimarySteppedDown",
                "primary changed during index build",
            ));
        }
        // Pin the prepared prefix. Ongoing unrelated writes must not move
        // the goal forward while the same scan waits for a new quorum.
        let target = *position.get_or_insert(status.applied.index);
        let sample = Duration::from_millis(50);
        let wait = crate::operation::remaining_time().map_or(sample, |t| t.min(sample));
        let required = match quorum {
            Bson::String(name) if name == "votingMembers" => Some(self.voters()),
            Bson::String(name) if name == "majority" => Some(self.voters() / 2 + 1),
            Bson::Int32(n) if *n >= 0 => Some(*n as usize),
            Bson::String(_) => None,
            _ => return Err(quorum_error("invalid index commit quorum")),
        };
        let ready = if let Some(n) = required {
            n <= 1 || group.peers_applied(target, n - 1, wait)?
        } else {
            let pattern = member.pattern(quorum.as_str().unwrap())?;
            let peers = group.peers(wait)?;
            member.satisfies(pattern, |i| {
                i == self.local_index()
                    || peers
                        .iter()
                        .any(|p| usize::from(p.node) == i && p.applied.index >= target)
            })?
        };
        crate::operation::check_wait()?;
        self.check_writable_term()?;
        Ok(ready)
    }

    pub(crate) fn effective_write(&self, cmd: &Document) -> Result<Document> {
        self.defaults().write(cmd)
    }

    // The router reports an impossible recipient write concern as the
    // command error, with the normalized concern in the diagnostic.
    pub(crate) fn check_router_concern(&self, cmd: &Document) -> Result<()> {
        let concern = self.effective_write(cmd)?;
        self.concern_config()?
            .check_write(&concern["w"])
            .map(|_| ())
            .map_err(|e| output_error(e, concern))
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn confirm_output(&self, store: &Store, cmd: &Document) -> Result<()> {
        let concern = self.effective_write(cmd)?;
        self.confirm_write(store, self.concern_config()?.as_ref(), &concern)
            .map_err(|e| output_error(e, concern))
    }

    // Output publication can run inside getMore. Only the member that
    // published the result can wait for the corresponding Raft position.
    pub(crate) fn output_ack(&self, store: &Store, cmd: &Document) -> Result<Option<Document>> {
        let concern = self.effective_write(cmd)?;
        let member = self.concern_config()?;
        Ok(self
            .confirm_write(store, &member, &concern)
            .err()
            .map(|error| {
                doc! {
                    "code":error.code,"codeName":error.name,
                    "errmsg":Bson::from_string_bytes(error.message.clone()),
                    "errInfo":concern_error(&error,concern)
                }
            }))
    }

    pub(super) fn confirm_write(
        &self,
        store: &Store,
        member: &Member,
        concern: &Document,
    ) -> Result<()> {
        let pattern = member.check_write(&concern["w"])?;
        let Some(group) = store.group() else {
            return Ok(());
        };
        let required = if concern.get_str("w") == Ok("majority") {
            (self.voters() / 2 + 1) as i32
        } else {
            concern.get_i32("w").unwrap_or_default()
        };
        if let Some(pattern) = pattern {
            if member.satisfies(pattern, |i| i == self.local_index())? {
                return Ok(());
            }
        } else if required <= 1 {
            return Ok(());
        }
        // A voter with fsyncLock can durably replicate Raft log entries
        // while its document store remains paused at an earlier position.
        // Keep the request's own position across unrelated concurrent writes.
        let target = POSITION
            .get()
            .unwrap_or_else(|| group.status().applied.index);
        let timeout = concern.get_i32("wtimeout").unwrap_or_default();
        let start = Instant::now();
        let deadline = (timeout > 0).then(|| Duration::from_millis(timeout as u64));
        loop {
            crate::operation::check_wait()?;
            // Admission has already certified this write. Check both the
            // Raft role and the published MongoDB role. A loss of quorum
            // can demote the latter before Raft learns a newer term.
            let status = group.status();
            if !status.is_leader
                || status.term != member.term as u64
                || self.signed_term() != i64::from(member.term)
                || MEMBER
                    .get()
                    .is_some_and(|started| started != i64::from(member.term))
            {
                return Err(Error::new(
                    189,
                    "PrimarySteppedDown",
                    "primary stepped down while waiting for replication",
                ));
            }
            let remaining = deadline
                .map(|limit| limit.saturating_sub(start.elapsed()))
                .unwrap_or(Duration::from_millis(200));
            if remaining.is_zero() {
                return Err(Error::new(
                    64,
                    "WriteConcernFailed",
                    "waiting for replication timed out",
                ));
            }
            let wait = remaining.min(Duration::from_millis(100));
            let wait = crate::operation::remaining_time().map_or(wait, |time| wait.min(time));
            let ready = match pattern {
                Some(pattern) => {
                    let peers = group.peers(wait)?;
                    member.satisfies(pattern, |i| {
                        i == self.local_index()
                            || peers
                                .iter()
                                .any(|p| usize::from(p.node) == i && p.applied.index >= target)
                    })?
                }
                None => group.peers_applied(target, required as usize - 1, wait)?,
            };
            crate::operation::check_wait()?;
            if ready {
                return Ok(());
            }
            std::thread::sleep(wait.min(Duration::from_millis(3)));
        }
    }

    pub(crate) fn acknowledge(
        &self,
        store: &Store,
        name: &str,
        command: &Document,
        reply: &mut Document,
    ) {
        if command.get_bool("autocommit") == Ok(false)
            && !matches!(name, "commitTransaction" | "abortTransaction")
        {
            return;
        }
        let timed_out = reply.get_i32("code") == Ok(50)
            && matches!(
                name,
                "insert" | "delete" | "update" | "bulkWrite" | "findAndModify" | "findandmodify"
            );
        if reply.contains_key("help") || !(timed_out || waits_for_write(name, reply)) {
            return;
        }
        // A malformed write concern already failed the command's own parser.
        let Ok(concern) = self.effective_write(command) else {
            return;
        };
        let check = if timed_out {
            if matches!(concern.get_i32("w"), Ok(0 | 1)) {
                return;
            }
            Err(Error::new(
                50,
                "MaxTimeMSExpired",
                "operation exceeded time limit",
            ))
        } else {
            self.concern_config()
                .and_then(|primary| self.confirm_write(store, &primary, &concern))
        };
        if let Err(error) = check {
            let mut detail = error.response();
            detail.remove("ok");
            detail.insert("errInfo", concern_error(&error, concern));
            reply.insert("writeConcernError", detail);
        }
    }
}

fn output_error(mut err: Error, concern: Document) -> Error {
    let info = concern_error(&err, concern);
    err.message.extend_from_slice(b"; Error details: ");
    if let Err(error) = crate::bson_diagnostic::document(&mut err.message, &info) {
        return error;
    }
    err
}

pub(super) fn concern_error(error: &Error, concern: Document) -> Document {
    let mut info = Document::new();
    if error.code == 64 {
        info.insert("wtimeout", true);
    }
    info.insert("writeConcern", concern);
    info
}

fn waits_for_write(name: &str, reply: &Document) -> bool {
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
    matches!(
        name,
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
            | "setIndexCommitQuorum"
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
            | "revokePrivilegesFromRole"
    )
}
