//! A single voter has no electable peer. A forced stepdown stops writes
//! under the store gate and a later election records a fresh durable term.
use super::*;
use crate::operation_command::truthy;

#[derive(Default, Clone, Copy)]
pub(super) enum Role {
    #[default]
    Primary,
    SteppingDown,
    Secondary {
        until: Instant,
        maintenance: u32,
    },
}

impl Role {
    pub(super) fn writable(self) -> bool {
        matches!(self, Self::Primary)
    }
    pub(super) fn secondary(self) -> bool {
        matches!(self, Self::Secondary { maintenance: 0, .. })
    }
    pub(super) fn state(self) -> i32 {
        match self {
            Self::Primary | Self::SteppingDown => 1,
            Self::Secondary { maintenance: 0, .. } => 2,
            Self::Secondary { .. } => 3,
        }
    }
    pub(super) fn name(self) -> &'static str {
        match self.state() {
            1 => "PRIMARY",
            2 => "SECONDARY",
            _ => "RECOVERING",
        }
    }
}

fn seconds(value: &Bson) -> Result<i64> {
    Ok(crate::key::numeric_truncated_integer(value)?.unwrap_or_default())
}

fn deadline(start: Instant, seconds: i64) -> Result<Instant> {
    // Match the command's signed seconds field without wrapping an Instant.
    let seconds = i32::try_from(seconds)
        .map_err(|_| Error::bad_value("period exceeds signed 32-bit seconds"))?;
    start
        .checked_add(Duration::from_secs(seconds.max(0) as u64))
        .ok_or_else(|| Error::bad_value("invalid deadline"))
}

struct StepDown {
    force: bool,
    catch_up: Instant,
    until: Instant,
}

impl StepDown {
    fn parse(cmd: &Document) -> Result<Self> {
        let force = cmd
            .get("force")
            .map(truthy)
            .transpose()?
            .unwrap_or_default();
        let period = match seconds(&cmd["replSetStepDown"])? {
            ..=-1 => {
                return Err(Error::bad_value(
                    "stepdown period must be a positive integer",
                ))
            }
            0 => 60,
            n => n,
        };
        let wait=match cmd.get("secondaryCatchUpPeriodSecs"){
            Some(v) if crate::compare::rank(v)!=10=>return Err(Error::new(14,"TypeMismatch",format!("Expected field \"secondaryCatchUpPeriodSecs\" to have numeric type, but found {}",crate::command::bson_type_name(v)))),
            Some(v)=>crate::key::numeric_integer(v)?.ok_or_else(||{
                let mut message=b"Expected field \"secondaryCatchUpPeriodSecs\" to have a value exactly representable as a 64-bit integer, but found secondaryCatchUpPeriodSecs: ".to_vec();
                crate::bson_diagnostic::value(&mut message,v).expect("numeric BSON diagnostic");
                Error::from_bytes(2,"BadValue",message)
            })?,
            None if force=>0,
            None=>10,
        };
        if wait < 0 {
            return Err(Error::bad_value(
                "secondaryCatchUpPeriodSecs period must be a positive or absent",
            ));
        }
        if wait > period {
            return Err(Error::bad_value(
                "stepdown period must be longer than secondaryCatchUpPeriodSecs",
            ));
        }
        let start = Instant::now();
        Ok(Self {
            force,
            catch_up: deadline(start, wait)?,
            until: deadline(start, period)?,
        })
    }

    fn handoff(&self, store: &Store, term: i64, voters: usize) -> Result<()> {
        let Some(group) = store.group() else {
            return self.wait();
        };
        let at = group.status().committed.index;
        loop {
            crate::session_cache::check_cancellation()?;
            if group.term() != term as u64 {
                return Err(Error::new(
                    189,
                    "PrimarySteppedDown",
                    "primary changed during stepdown",
                ));
            }
            let left = self.catch_up.saturating_duration_since(Instant::now());
            if self.force && left.is_zero() {
                break;
            }
            let peers =
                group.peers(left.clamp(Duration::from_millis(20), Duration::from_millis(150)))?;
            let mut caught_up = peers.iter().filter(|p| p.applied.index >= at);
            if caught_up.clone().count() >= voters / 2 && caught_up.any(|p| p.electable) {
                break;
            }
            if Instant::now() >= self.catch_up {
                self.wait()?;
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        if Instant::now() >= self.until {
            self.wait()?;
        }
        group.step_down(term as u64, self.until)?;
        Ok(())
    }

    fn wait(&self) -> Result<()> {
        while let Some(left) = self.catch_up.checked_duration_since(Instant::now()) {
            // After entering stepdown the reference waits for the specified
            // catch-up period. Explicit interrupts and shutdown still apply.
            crate::session_cache::check_cancellation()?;
            std::thread::sleep(left.min(Duration::from_millis(20)));
        }
        if Instant::now() >= self.until {
            return Err(Error::new(262,"ExceededTimeLimit","By the time we were ready to step down, we were already past the time we were supposed to step down until"));
        }
        if !self.force {
            let now = DateTime::now();
            let date = now.try_to_rfc3339_string().map_err(|_| invalid_state())?;
            let time = format!(
                "{}.{:03}+00:00",
                &date[..19],
                now.timestamp_millis().rem_euclid(1000)
            );
            return Err(Error::new(262,"ExceededTimeLimit",format!("No electable secondaries caught up as of {time}. Please use the replSetStepDown command with the argument {{force: true}} to force node to step down.")));
        }
        Ok(())
    }
}

impl Node {
    pub(crate) fn writable_primary(&self) -> bool {
        self.signed_term() > 0
    }

    /// Executed under the store gate. An invocation started before an
    /// election must not publish its pending writes in the new term.
    pub(crate) fn check_writable_term(&self) -> Result<()> {
        let now = self.signed_term();
        if now <= 0 || MEMBER.get().is_some_and(|started| started != now) {
            return Err(Error::new(10107, "NotWritablePrimary", "not primary"));
        }
        Ok(())
    }

    fn signal(&self, state: &mut Topology) {
        state.counter += 1;
        self.changed.notify_all();
    }

    fn step_down(&self, store: &Store, request: StepDown) -> Result<Document> {
        let term = {
            let mut state = self.lock()?;
            if !state.role.writable() {
                return Err(Error::new(
                    10107,
                    "NotWritablePrimary",
                    "not primary so can't step down",
                ));
            }
            let term = self.log_term();
            // A writer already holding the gate either commits completely
            // before the transition or checks this term on the other side.
            store.fence_primary(|| self.log_term.store(-term, Ordering::Release))?;
            state.role = Role::SteppingDown;
            self.signal(&mut state);
            term
        };
        // Participant owners can need the topology mutex. Keep it free
        // while draining them and while waiting for the catch-up period.
        let result = self
            .participants
            .interrupt(|_| true)
            .and_then(|()| request.handoff(store, term, self.voters()));
        let mut state = self.lock()?;
        if result.is_ok() || store.group().is_some_and(|g| g.term() != term as u64) {
            state.group.leader = None;
            state.role = Role::Secondary {
                until: if result.is_ok() {
                    request.until
                } else {
                    Instant::now()
                },
                maintenance: 0,
            };
        } else {
            state.role = Role::Primary;
            self.log_term.store(term, Ordering::Release);
        }
        self.signal(&mut state);
        result?;
        Ok(doc! {"ok":1.0})
    }

    pub(crate) fn elect_if_due(&self, store: &Store, worker: &mut Worker) -> Result<()> {
        if self.peers.is_some() {
            return self.sync_group(store, worker);
        }
        if self.signed_term() >= 0 {
            return Ok(());
        }
        let mut state = self.lock()?;
        self.elect(store, worker, &mut state)
    }

    fn elect(&self, store: &Store, worker: &mut Worker, state: &mut Topology) -> Result<()> {
        let Role::Secondary {
            until,
            maintenance: 0,
        } = state.role
        else {
            return Ok(());
        };
        if Instant::now() < until {
            return Ok(());
        }
        let old = state.member.as_ref().ok_or_else(uninitialized)?;
        let mut config = old.config.clone();
        let term = old.term.checked_add(1).ok_or_else(invalid_state)?;
        config.insert("term", term);
        let elected = store.transaction(worker, |tx| {
            tx.internal_write(|tx| {
                let before = self.last();
                let at = tx.advance_replica_time()?;
                let mut elected = Member::new(self, config, at, before)?;
                elected.election_reason = "singleNodePromptElection";
                tx.start_oplog(at, i64::from(term), false, &self.oplog)?;
                tx.delete("local", COLLECTION, &Bson::String(self.name.clone()))?;
                tx.insert("local", COLLECTION, &elected.config)?;
                Ok(elected)
            })
        })?;
        self.committed(elected.election);
        state.member = Some(Arc::new(elected));
        state.role = Role::Primary;
        self.log_term.store(i64::from(term), Ordering::Release);
        self.signal(state);
        Ok(())
    }

    pub(super) fn transition(
        &self,
        store: &Store,
        worker: &mut Worker,
        name: &str,
        cmd: &Document,
    ) -> Result<Document> {
        if name == "replSetStepUp" {
            if let Some(group) = store.group() {
                let failed = || Error::new(125, "CommandFailed", "Election failed.");
                if !self.writable_primary() && !group.campaign() {
                    return Err(failed());
                }
                let start = Instant::now();
                while !self.writable_primary() {
                    crate::session_cache::check_interrupt()?;
                    if start.elapsed() > Duration::from_secs(5) {
                        return Err(failed());
                    }
                    self.sync_group(store, worker)?;
                    std::thread::sleep(Duration::from_millis(10));
                }
                return Ok(doc! {"ok":1.0});
            }
        }
        if name == "replSetStepDown" {
            return self.step_down(store, StepDown::parse(cmd)?);
        }
        let mut state = self.lock()?;
        let mut response = Document::new();
        let old = state.role;
        let before = state.role.state();
        match name {
            "replSetAbortPrimaryCatchUp" => {
                return Err(Error::new(
                    20,
                    "IllegalOperation",
                    "The node is not in catch-up mode.",
                ))
            }
            "replSetStepUp" => {
                self.elect(store, worker, &mut state)?;
                if !state.role.writable() {
                    return Err(Error::new(125, "CommandFailed", "Election failed."));
                }
            }
            "replSetFreeze" => {
                let Role::Secondary { until, .. } = &mut state.role else {
                    return Err(Error::new(
                        95,
                        "NotSecondary",
                        "Cannot freeze node when primary or running for election, state: Primary",
                    ));
                };
                let duration = seconds(&cmd[name])?;
                let next = deadline(Instant::now(), duration)?;
                if duration == 0 {
                    *until = next;
                    response.insert("info", "unfreezing");
                } else {
                    *until = (*until).max(next);
                    if duration == 1 {
                        response.insert("warning", "you really want to freeze for only 1 second?");
                    }
                }
            }
            "replSetMaintenance" => {
                let Role::Secondary { maintenance, .. } = &mut state.role else {
                    return Err(Error::new(
                        95,
                        "NotSecondary",
                        "primaries can't modify maintenance mode",
                    ));
                };
                *maintenance = if truthy(&cmd[name])? {
                    maintenance.checked_add(1).ok_or_else(invalid_state)?
                } else {
                    maintenance.checked_sub(1).ok_or_else(|| {
                        Error::new(96, "OperationFailed", "already out of maintenance mode")
                    })?
                };
            }
            "replSetSyncFrom" => {
                let host = cmd[name].as_str().unwrap_or_default();
                crate::server_admin::validate_host(host)?;
                if before == 1 {
                    return Err(Error::new(95, "NotSecondary", "primaries don't sync"));
                }
                let address = if host.ends_with(']') || !host.contains(':') {
                    format!("{host}:27017")
                } else {
                    host.to_owned()
                };
                if state.member.as_ref().is_some_and(|m| m.host == address) {
                    return Err(Error::new(
                        72,
                        "InvalidOptions",
                        "I cannot sync from myself",
                    ));
                }
                if let Some(peers) = self.peers.as_ref().filter(|p| p.hosts.contains(&address)) {
                    // Raft already follows its leader. A request to keep
                    // following that same upstream needs no configuration
                    // change. Never acknowledge a different source.
                    let requested = state
                        .group
                        .leader
                        .filter(|&id| {
                            state.role.secondary()
                                && peers
                                    .upstream(peers.local, Some(id))
                                    .is_some_and(|(source, _)| source == address)
                        })
                        .ok_or_else(|| {
                            Error::unsupported(
                                "the Mako Raft leader determines the synchronization source",
                            )
                        })?;
                    let term = state.member.as_ref().ok_or_else(uninitialized)?.term;
                    drop(state);
                    let group = store.group().ok_or_else(invalid_state)?;
                    let reports = group.peers(Duration::from_millis(700))?;
                    let local = group.status();
                    if local.is_leader
                        || local.failure.is_some()
                        || local.leader != Some(requested)
                        || i32::try_from(local.term) != Ok(term)
                        || !reports.iter().any(|peer| {
                            peer.node == requested
                                && peer.is_leader
                                && peer.term == local.term
                                && !peer.recovering
                        })
                    {
                        return Err(Error::new(
                            125,
                            "CommandFailed",
                            "Requested sync source is unavailable",
                        ));
                    }
                    return Ok(doc! {"ok": 1.0});
                }
                return Err(Error::new(
                    74,
                    "NodeNotFound",
                    format!("Could not find member \"{address}\" in replica set"),
                ));
            }
            _ => unreachable!(),
        }
        if let (Some(group), Role::Secondary { until, maintenance }) = (store.group(), state.role) {
            if let Err(error) = group.defer_election(until, maintenance != 0) {
                state.role = old;
                return Err(error.into());
            }
        }
        if before != state.role.state() {
            self.signal(&mut state);
        }
        if self.peers.is_none() {
            self.elect(store, worker, &mut state)?;
        }
        response.insert("ok", 1.0);
        Ok(response)
    }
}

impl Node {
    /// Read commands that permit an override still require secondaryOk
    /// through a read preference. Cursor continuations have their own rules.
    pub(crate) fn check_secondary(&self, name: &str, cmd: &Document) -> Result<()> {
        if self.signed_term() >= 0
            || cmd.get_str("$db") == Ok("local")
            || cmd.get_bool("help") == Ok(true)
        {
            return Ok(());
        }
        let key = match name {
            "findandmodify" => "findAndModify",
            "mapreduce" => "mapReduce",
            _ => name,
        };
        let Some(descriptor) = crate::command_listing::descriptor(key) else {
            return Ok(());
        };
        if descriptor.get_bool("secondaryOk") == Ok(true) {
            return Ok(());
        }
        let role = self.lock()?.role;
        if role.writable() {
            return Ok(());
        }
        if descriptor.get_bool("secondaryOverrideOk") != Ok(true) || cmd.contains_key("txnNumber") {
            return Err(Error::new(10107, "NotWritablePrimary", "not master"));
        }
        let preference = cmd
            .get_document("$readPreference")
            .ok()
            .and_then(|r| r.get_str("mode").ok());
        if !matches!(
            preference,
            Some("secondary" | "secondaryPreferred" | "primaryPreferred" | "nearest")
        ) {
            return Err(Error::new(
                13435,
                "NotPrimaryNoSecondaryOk",
                "not master and slaveOk=false",
            ));
        }
        if role.state() == 3 {
            return Err(Error::new(
                13436,
                "NotPrimaryOrSecondary",
                "node is recovering",
            ));
        }
        if name == "aggregate"
            && (self.peers.is_none() || !cfg!(target_os = "linux"))
            && cmd
                .get_array("pipeline")
                .ok()
                .and_then(|p| p.last()?.as_document())
                .is_some_and(|stage| stage.contains_key("$out") || stage.contains_key("$merge"))
        {
            return Err(Error::new(
                189,
                "PrimarySteppedDown",
                "PlanExecutor error during aggregation :: caused by :: No primary exists currently",
            ));
        }
        Ok(())
    }

    pub(crate) fn state_labels(&self, name: &str, cmd: &Document, reply: &mut Document) {
        if !matches!(reply.get_i32("code"), Ok(10107 | 13435 | 13436 | 189)) {
            return;
        }
        if cmd.contains_key("txnNumber") {
            let label = if cmd.get_bool("autocommit") == Ok(false)
                && !matches!(name, "commitTransaction" | "abortTransaction")
            {
                "TransientTransactionError"
            } else {
                "RetryableWriteError"
            };
            reply.insert("errorLabels", vec![label]);
        } else if name == "aggregate"
            && cmd
                .get_array("pipeline")
                .ok()
                .and_then(|p| p.first()?.as_document())
                .is_some_and(|stage| stage.contains_key("$changeStream"))
        {
            reply.insert("errorLabels", vec!["ResumableChangeStreamError"]);
        }
    }
}
