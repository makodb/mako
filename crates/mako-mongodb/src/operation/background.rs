//! Maintenance operations use listener-owned cancellation tokens. They have
//! an opid even while queued, but never consume a network connection slot.
use super::*;

pub(crate) struct Background {
    connection: Connection,
    active: Arc<Active>,
    description: Arc<Description>,
}

pub(super) struct Description {
    name: &'static str,
    scan: Mutex<Option<Scan>>,
}

struct Scan {
    started: Instant,
    namespace: String,
    command: Document,
    total: Option<u64>,
    done: u64,
}

impl Background {
    pub(crate) fn register(name: &'static str) -> Result<Self> {
        let registry = registry()?;
        let description = Arc::new(Description {
            name,
            scan: Mutex::new(None),
        });
        let mut state = registry.state.lock().map_err(|_| poisoned())?;
        // Network connection identifiers start at one. Choose an unused
        // internal identifier under the same lock used to reserve it.
        let id = state
            .connections
            .keys()
            .next()
            .copied()
            .unwrap_or(0)
            .min(0)
            .checked_sub(1)
            .ok_or_else(|| Error::new(1, "InternalError", "no background identifiers available"))?;
        state.connections.insert(
            id,
            Client {
                background: Some(Arc::clone(&description)),
                owner: None,
                address: None,
                metadata: None,
                operation: None,
            },
        );
        drop(state);
        let connection = Connection { registry, id };
        let active = connection.activate(&Document::new(), false)?;
        Ok(Self {
            connection,
            active,
            description,
        })
    }

    pub(crate) fn enter(&self) -> Scope {
        self.connection.enter(Arc::clone(&self.active), None)
    }

    pub(crate) fn scan(
        &self,
        namespace: String,
        command: Document,
        total: Option<u64>,
    ) -> Result<()> {
        *self.description.scan.lock().map_err(|_| poisoned())? = Some(Scan {
            started: Instant::now(),
            namespace,
            command,
            total,
            done: 0,
        });
        Ok(())
    }

    pub(crate) fn advance(&self, done: u64) -> Result<()> {
        if let Some(scan) = self
            .description
            .scan
            .lock()
            .map_err(|_| poisoned())?
            .as_mut()
        {
            scan.done = done;
        }
        Ok(())
    }
}

impl Description {
    pub(super) fn describe(
        &self,
        host: &str,
        time: &str,
        operation: Option<&Active>,
    ) -> Result<Document> {
        let mut row = doc! {"type":"op","host":host,"desc":self.name,"active":false,
        "currentOpTime":time,"isFromUserConnection":false};
        if let Some(op) = operation {
            row.insert("opid", op.id as i32);
            if op.interrupted.load(Ordering::Acquire) != 0 {
                row.insert("killPending", true);
            }
            row.insert(
                "numInterruptChecks",
                op.checks.load(Ordering::Relaxed) as i64,
            );
        }
        let info = self.scan.lock().map_err(|_| poisoned())?;
        if let Some(scan) = info.as_ref() {
            let elapsed = scan.started.elapsed();
            let ns = &scan.namespace;
            row.extend(doc! {"secs_running":elapsed.as_secs() as i64,
            "microsecs_running":elapsed.as_micros() as i64,"op":"none","ns":ns,
            "redacted":false,"command":&scan.command});
            if let Some(total) = scan.total {
                let done = scan.done;
                let pct = done.saturating_mul(100).checked_div(total).unwrap_or(0);
                row.insert(
                    "msg",
                    format!(
                        "Scanning namespace {ns} Scanning namespace {ns}: {done}/{total} {pct}%"
                    ),
                );
                row.insert("progress", doc! {"done":done as i64,"total":total as i64});
            }
        } else {
            row.extend(doc! {"op":"none","ns":"","redacted":false,"command":{}});
        }
        Ok(row)
    }
}
