//! Two-phase commit for the explicitly paired loopback deployment.
//! Only a coordinator record written alongside the local changes can
//! authorize publication. Neither a caller nor a recovery token chooses
//! a peer, supplies an outcome, or provides storage changes.
use super::*;
use crate::{
    replica::{
        metrics::Activity,
        participant::{Attempt, Participant},
    },
    storage::{
        batch::Pending,
        distributed::{busy, Ticket},
    },
};
use std::sync::Mutex;

const COMMAND: &str = "_makoParticipant";

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Decisions {
    // Serialize durable decisions, including recovery after a lost reply.
    // Status callbacks must never wait on this lock.
    gate: Mutex<Option<PreparedActivity>>,
    active: Mutex<Option<Ticket>>,
    #[cfg(feature = "test-memory")]
    probe: Option<fn(&'static str)>,
}

// Only the opt-in contract example installs a probe. It runs on the
// coordinator, after storage has released its publication lock. The
// normal server has no command, environment switch or flag for this.
#[cfg(feature = "test-memory")]
impl crate::startup::Startup {
    pub fn install_commit_probe(&mut self, notify: fn(&'static str)) -> Result<()> {
        let peer = self
            .shard_peer
            .as_mut()
            .filter(|p| !p.config)
            .ok_or_else(unavailable)?;
        if peer.decisions.probe.is_some() {
            return Err(invalid());
        }
        peer.decisions.probe = Some(notify);
        Ok(())
    }
}

// The storage record survives restart. Process statistics live only until
// shutdown and should count the outcome once when the receipt is written.
struct PreparedActivity {
    activity: Activity,
    report: Document,
}

struct Active<'a>(&'a Decisions);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Complete,
    AwaitingConfirmation,
}

fn decision(commit: bool) -> &'static str {
    if commit {
        "committed"
    } else {
        "aborted"
    }
}

struct Member<'a> {
    node: &'a Node,
    peer: &'a Peer,
    store: &'a Store,
    worker: &'a mut Worker,
}

impl Member<'_> {
    fn validate(&self, ticket: &Ticket) -> Result<String> {
        let local = self.node.config_address()?.0;
        let (config, data) = if self.peer.config {
            (&self.peer.address, &local)
        } else {
            (&local, &self.peer.address)
        };
        if config != &ticket.config || data != &ticket.data {
            return Err(unavailable());
        }
        self.node.check_writable_term()?;
        Ok(local)
    }

    fn exchange(&self, op: &str, ticket: &Ticket) -> Result<String> {
        let mut session = self.peer.connect(&self.validate(ticket)?)?;
        let reply = session.checked(&doc! {COMMAND:op,"ticket":ticket.document(),"$db":"admin"})?;
        if reply.get_document("ticket") != Ok(&ticket.document()) {
            return Err(invalid());
        }
        Ok(reply.get_str("phase").map_err(|_| invalid())?.to_owned())
    }

    fn current(&mut self) -> Result<Option<(Ticket, bool)>> {
        self.store
            .read_transaction(self.worker, |tx| tx.coordinator())
    }

    // A pending record is a durable abort once its originating coordinator
    // leaves the protocol. Read the live marker first, so an in-flight commit
    // can only delay a decision, never turn a commit into an abort.
    fn status(&mut self, ticket: &Ticket) -> Result<&'static str> {
        let live = self
            .peer
            .decisions
            .active
            .lock()
            .map_err(|_| busy())?
            .as_ref()
            == Some(ticket);
        let (saved, committed) = self.current()?.ok_or_else(invalid)?;
        if &saved != ticket {
            return Err(busy());
        }
        // The participant may initiate recovery before the coordinator
        // starts sending its own completion request.
        if committed {
            self.store.sync_decision()?;
        }
        Ok(if live && !committed {
            "preparing"
        } else {
            decision(committed)
        })
    }

    fn prepare(
        &mut self,
        ticket: &Ticket,
        slot: &mut Option<PreparedActivity>,
    ) -> Result<&'static str> {
        if self.exchange("status", ticket)? != "preparing" {
            return Err(busy());
        }
        if let Some(old) = self
            .store
            .read_transaction(self.worker, |tx| tx.prepared_transaction())?
        {
            if old != *ticket {
                return Err(busy());
            }
            self.store.sync_decision()?;
        } else {
            let entry = self.node.participants.get(&ticket.id)?;
            let mut owner = Participant::checkout(&entry)?;
            let mut active = owner.prepare(ticket.number)?;
            let report = active
                .pending
                .commit_report(doc! {"w":"majority","j":true})?;
            self.store
                .prepare_participant(self.worker, ticket, &active.pending)?;
            active.activity.prepared();
            *slot = Some(PreparedActivity {
                activity: active.activity,
                report,
            });
        }
        Ok("prepared")
    }

    fn finish(
        &mut self,
        ticket: &Ticket,
        slot: &mut Option<PreparedActivity>,
    ) -> Result<&'static str> {
        let commit = match self.exchange("status", ticket)?.as_str() {
            "committed" => true,
            "aborted" => false,
            "preparing" => return Err(busy()),
            _ => return Err(invalid()),
        };
        let entry = self.node.participants.get(&ticket.id)?;
        let mut owner = Participant::checkout(&entry)?;
        let term = self.node.term()?;
        self.store.transaction(self.worker, |tx| {
            tx.finish_participant(ticket, commit, term)
        })?;
        self.store.sync_decision()?;
        owner.resolve(ticket.number, commit);
        if let Some(prepared) = slot.take() {
            if commit {
                prepared.activity.commit_prepared(prepared.report);
            }
        }
        Ok(decision(commit))
    }

    // An interrupted request or either process restarting can leave a
    // durable decision to finish. Keep the record until the participant
    // echoes that same decision after flushing its own receipt.
    fn complete(&mut self) -> Result<()> {
        let Some((ticket, committed)) = self.current()? else {
            return Ok(());
        };
        self.store.sync_decision()?;
        #[cfg(feature = "test-memory")]
        if let Some(notify) = self.peer.decisions.probe.filter(|_| committed) {
            notify("decided");
        }
        if self.exchange("finish", &ticket)? != decision(committed) {
            return Err(invalid());
        }
        #[cfg(feature = "test-memory")]
        if let Some(notify) = self.peer.decisions.probe.filter(|_| committed) {
            notify("confirmed");
        }
        self.store
            .transaction(self.worker, |tx| tx.forget_decision(&ticket, committed))?;
        self.store.sync_decision()
    }

    fn publish(
        &mut self,
        attempt: Attempt<'_>,
        pending: Box<Pending>,
        activity: &mut Activity,
    ) -> Result<Outcome> {
        let ticket = Ticket::new(
            attempt,
            self.node.config_address()?.0,
            self.peer.address.clone(),
        );
        let _gate = acquire(|| self.peer.decisions.gate.try_lock())?;
        self.complete()?;
        pending.check_distributed()?;
        *self.peer.decisions.active.lock().map_err(|_| busy())? = Some(ticket.clone());
        let active = Active(&self.peer.decisions);
        let result = (|| {
            self.store
                .transaction(self.worker, |tx| tx.begin_decision(&ticket))?;
            self.store.sync_decision()?;
            if self.exchange("prepare", &ticket)? != "prepared" {
                return Err(invalid());
            }
            #[cfg(feature = "test-memory")]
            if let Some(notify) = self.peer.decisions.probe {
                notify("prepared");
            }
            self.store.commit_batch(self.worker, pending, |tx| {
                // The local participant votes only after validating its
                // complete batch under the publication lock.
                activity.prepared();
                tx.save_transaction(attempt, None)?;
                tx.commit_decision(&ticket)
            })
        })();
        drop(active);
        // Never issue abort on a lost commit reply. Only the durable state
        // drives the outcome, including an interruption during local commit.
        let completion = self.complete();
        result?;
        Ok(if completion.is_ok() {
            Outcome::Complete
        } else {
            Outcome::AwaitingConfirmation
        })
    }
}

pub(crate) fn coordinate(
    node: &Node,
    store: &Store,
    worker: &mut Worker,
    attempt: Attempt<'_>,
    pending: Box<Pending>,
    activity: &mut Activity,
) -> Result<Outcome> {
    let peer = node
        .shard_peer
        .as_ref()
        .filter(|p| !p.config && active())
        .ok_or_else(unavailable)?;
    Member {
        node,
        peer,
        store,
        worker,
    }
    .publish(attempt, pending, activity)
}

/// Internal control requests have no public command registration. The only
/// permitted messages are direct to a member of an opted-in loopback pair.
pub(crate) fn internal(
    node: &Node,
    store: &Store,
    worker: &mut Worker,
    name: &str,
    command: &Document,
) -> Option<Result<Document>> {
    let peer = node
        .shard_peer
        .as_ref()
        .filter(|_| !active() && name == COMMAND)?;
    Some((|| {
        if command.len() != 3 || command.get_str("$db") != Ok("admin") {
            return Err(invalid());
        }
        let ticket = Ticket::parse(command.get_document("ticket").map_err(|_| invalid())?)?;
        let mut member = Member {
            node,
            peer,
            store,
            worker,
        };
        member.validate(&ticket)?;
        let phase = match (peer.config, command.get_str(COMMAND)) {
            (false, Ok("status")) => member.status(&ticket)?,
            (true, Ok(op @ ("prepare" | "finish"))) => {
                let mut gate = acquire(|| peer.decisions.gate.try_lock())?;
                if op == "prepare" {
                    member.prepare(&ticket, &mut gate)?
                } else {
                    member.finish(&ticket, &mut gate)?
                }
            }
            _ => return Err(invalid()),
        };
        Ok(doc! {"ok":1.0,"ticket":ticket.document(),"phase":phase})
    })())
}

pub(crate) fn recover(node: &Node, store: &Store, worker: &mut Worker, name: &str) -> Result<()> {
    let Some(peer) = node.shard_peer.as_ref() else {
        return Ok(());
    };
    if matches!(
        canonical(name),
        "hello" | "isMaster" | "getCmdLineOpts" | "fsyncUnlock"
    ) || !node.writable_primary()
        || (!active() && !peer.config)
    {
        return Ok(());
    }
    let mut member = Member {
        node,
        peer,
        store,
        worker,
    };
    if peer.config {
        if let Some(ticket) =
            store.read_transaction(member.worker, |tx| tx.prepared_transaction())?
        {
            let mut gate = acquire(|| peer.decisions.gate.try_lock())?;
            // A concurrent completion may already have removed the record.
            if store.read_transaction(member.worker, |tx| tx.prepared_transaction())?
                == Some(ticket.clone())
            {
                member.finish(&ticket, &mut gate)?;
            }
        }
    } else if member.current()?.is_some() {
        let _gate = acquire(|| peer.decisions.gate.try_lock())?;
        member.complete()?;
    }
    Ok(())
}
