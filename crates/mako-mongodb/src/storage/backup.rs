//! An fsync lock excludes new mutations without blocking snapshot readers.
//! Lock order is catalog, then backup state. Writers release the catalog
//! before going to sleep so a new reader or the unlock command can proceed.
use super::*;
use crate::{administrative::Request, operation};
use std::{
    sync::{Condvar, MutexGuard},
    time::Duration,
};

const URL: &str = "http://dochub.mongodb.org/core/fsynccommand";
pub(crate) const COMMANDS: [(&str, &str); 3] = [
    ("fsync", URL),
    ("fsyncUnlock", "no help defined"),
    ("lockInfo", "show all lock info on the server"),
];

#[derive(Default)]
pub(super) struct Backup {
    state: Mutex<State>,
    wake: Condvar,
}

#[derive(Default)]
struct State {
    count: i64,
    owner: i32,
    files: Vec<sto_rocksdb::FileRetention>,
    application: Option<raft_host::ApplicationPause>,
    stopping: bool,
}

fn poisoned() -> Error {
    Error::new(1, "InternalError", "backup lock is poisoned")
}

impl State {
    fn serving(&self) -> Result<()> {
        if self.stopping {
            return Err(Error::new(
                11600,
                "InterruptedAtShutdown",
                "interrupted at shutdown",
            ));
        }
        crate::session_cache::check_interrupt()
    }
}

impl Store {
    // A diagnostic write must never queue behind fsyncLock on behalf of a
    // reader. Holding the catalog gate prevents a concurrent lock transition.
    pub(super) fn diagnostic_write_allowed(&self) -> Result<bool> {
        let state = self.backup.state.lock().map_err(|_| poisoned())?;
        Ok(state.count == 0 && !state.stopping)
    }

    /// Selection can end without a transaction, for example for an update
    /// matching no documents. Check admission before selection as well as
    /// under the gate when publishing the write.
    pub(crate) fn await_write_access(&self) -> Result<()> {
        drop(self.lock_gate()?);
        Ok(())
    }

    pub(super) fn lock_gate(&self) -> Result<MutexGuard<'_, BTreeSet<String>>> {
        loop {
            let gate = self.lock_catalog()?;
            let mut state = self.backup.state.lock().map_err(|_| poisoned())?;
            state.serving()?;
            if state.count == 0 {
                return Ok(gate);
            }
            drop(gate);
            let _waiting = operation::BackupWait::enter();
            while state.count > 0 {
                state.serving().map_err(Error::before_execution)?;
                // killOp and session interrupts set cooperative cancellation
                // flags. Only the last unlock wakes the entire queue.
                let tick = Duration::from_millis(10);
                let timeout = operation::remaining_time()
                    .filter(|d| !d.is_zero())
                    .map_or(tick, |d| tick.min(d));
                state = self
                    .backup
                    .wake
                    .wait_timeout(state, timeout)
                    .map_err(|_| poisoned())?
                    .0;
            }
        }
    }

    pub(crate) fn stop_backups(&self) {
        self.backup
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stopping = true;
        self.backup.wake.notify_all();
    }

    /// After the last worker exits, release retained files. An embedded
    /// store may subsequently be served by a new listener.
    pub(crate) fn reset_backups(&self) {
        *self.backup.state.lock().unwrap_or_else(|e| e.into_inner()) = State::default();
    }

    pub(crate) fn backup_command(
        &self,
        name: &str,
        help: &str,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
    ) -> Result<Document> {
        let req = if name == "lockInfo" {
            let req = Request::parse(command, raw, name, false)?;
            for field in &req.fields.0[1..] {
                if !field
                    .name
                    .as_str()
                    .is_some_and(|key| crate::request_metadata::FIELDS.contains(&key))
                {
                    return Err(crate::ddl_request::unknown(name, &field.name));
                }
            }
            req
        } else {
            let req = Request::legacy(command, raw, name, sequences)?;
            if let Some(ns) = req.fields.0[0].value.as_string_bytes() {
                crate::deployment_command::legacy_name(ns)?;
            }
            req
        };
        if req.help_requested()? {
            return Ok(doc! {"help":format!("help for: {name} {help}"),"ok":1.0});
        }
        operation::set_deadline(req.options(true)?);
        match name {
            "fsyncUnlock" => self.unlock_backup(),
            "lockInfo" => self.lock_info(),
            "fsync" => {
                let lock = req
                    .fields
                    .0
                    .iter()
                    .find(|field| field.name == "lock")
                    .map(|field| crate::operation_command::truthy(&field.value))
                    .transpose()?
                    .unwrap_or(false);
                self.flush(lock)
            }
            _ => unreachable!(),
        }
    }

    fn flush(&self, lock: bool) -> Result<Document> {
        // Drain earlier applications and atomically exclude future writes
        // before reporting successful completion to the backup client.
        let _gate = self.lock_catalog()?;
        let local = self.member_local();
        let _local_gate = local.map(|s| s.lock_catalog()).transpose()?;
        let mut state = self.backup.state.lock().map_err(|_| poisoned())?;
        state.serving()?;
        let retain = lock && state.count == 0;
        // The catalog gates stop local writers. The Raft host has its own
        // application thread for remote writes and checkpoint installation.
        // Acquire its lease before flushing either directory. An error at
        // any later step drops the lease without publishing a backup lock.
        let application = if let Some(group) = self.group().filter(|_| retain) {
            let timeout = operation::remaining_time().unwrap_or(Duration::from_secs(30));
            let result = group.pause_application(timeout);
            state.serving()?;
            Some(result?)
        } else {
            None
        };
        let mut retained = Vec::new();
        retained.extend(self.database.flush(retain)?);
        if let Some(local) = local {
            retained.extend(local.database.flush(retain)?);
        }
        state.serving()?;
        if !lock {
            return Ok(doc! {"numFiles":1,"ok":1.0});
        }
        if state.count == 0 {
            state.owner = operation::current_id().unwrap_or(0);
            state.files = retained;
            state.application = application;
        }
        state.count = state
            .count
            .checked_add(1)
            .ok_or_else(|| Error::new(1, "InternalError", "too many fsync locks"))?;
        Ok(
            doc! {"info":"now locked against writes, use db.fsyncUnlock() to unlock",
            "lockCount":state.count,"seeAlso":URL,"ok":1.0},
        )
    }

    fn unlock_backup(&self) -> Result<Document> {
        let mut state = self.backup.state.lock().map_err(|_| poisoned())?;
        state.serving()?;
        if state.count == 0 {
            return Err(Error::new(
                20,
                "IllegalOperation",
                "fsyncUnlock called when not locked",
            ));
        }
        if state.count == 1 {
            while let Some(files) = state.files.last_mut() {
                files.release().map_err(sto_rocksdb::Error::from)?;
                state.files.pop();
            }
            state.application = None;
            self.backup.wake.notify_all();
        }
        state.count -= 1;
        Ok(doc! {"info":"fsyncUnlock completed","lockCount":state.count,"ok":1.0})
    }

    fn backup_owner(&self) -> Result<Option<i32>> {
        let state = self.backup.state.lock().map_err(|_| poisoned())?;
        Ok((state.count > 0).then_some(state.owner))
    }

    pub(crate) fn describe_backup(&self, mut reply: Document) -> Result<Document> {
        if reply.contains_key("inprog") && self.backup_owner()?.is_some() {
            reply.remove("ok");
            reply.insert("fsyncLock", true);
            reply.insert(
                "info",
                "use db.fsyncUnlock() to terminate the fsync write/snapshot lock",
            );
            reply.insert("ok", 1.0);
        }
        Ok(reply)
    }

    fn lock_info(&self) -> Result<Document> {
        let Some(owner) = self.backup_owner()? else {
            return Ok(doc! {"lockInfo":[],"ok":1.0});
        };
        let mut waiting = Vec::new();
        for mut row in operation::registry()?.snapshot(false)? {
            if row.get_bool("waitingForLock") != Ok(true) {
                continue;
            }
            operation::truncate(&mut row)?;
            let mut client = Document::new();
            for key in ["desc", "connectionId", "client", "opid"] {
                if let Some(value) = row.remove(key) {
                    client.insert(key, value);
                }
            }
            let mut debug = Document::new();
            for key in ["ns", "command", "secs_running"] {
                if let Some(value) = row.remove(key) {
                    debug.insert(key, value);
                }
            }
            debug.insert("numYields", 0);
            client.insert("debugInfo", debug);
            waiting.push(lock_request(client, false));
        }
        let client =
            doc! {"desc":"fsyncLockWorker","opid":owner,"debugInfo":{"ns":"","numYields":0}};
        let mut rows = Vec::new();
        for index in 0..3 {
            let mut granted = if index == 1 {
                waiting.clone()
            } else {
                Vec::new()
            };
            granted.push(lock_request(client.clone(), index != 1));
            let pending = if index == 2 {
                std::mem::take(&mut waiting)
            } else {
                Vec::new()
            };
            let id = (1_i64 << 60) + index;
            rows.push(doc!{"resourceId":format!("{{{id}: Global, {index}}}"), "granted":granted,"pending":pending});
        }
        Ok(doc! {"lockInfo":rows,"ok":1.0})
    }
}

fn lock_request(client: Document, shared: bool) -> Document {
    // Backup requests do not convert an existing grant into another mode.
    doc! {
        "mode": if shared {"S"} else {"IX"},
        "convertMode": "NONE",
        "enqueueAtFront": shared,
        "compatibleFirst": shared,
        "debugInfo": "",
        "clientInfo": client,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_lock_diagnostic_reports_nonconverting_requests() {
        for (shared, mode) in [(true, "S"), (false, "IX")] {
            let row = lock_request(doc! {"opid": 1}, shared);
            assert_eq!(row.get_str("mode"), Ok(mode));
            assert_eq!(row.get_str("convertMode"), Ok("NONE"));
        }
    }
}
