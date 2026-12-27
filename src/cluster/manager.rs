//! Separate cluster authority. The host provides metadata durability and peer
//! transport; this coordinator owns no row store or transaction participant.
use crate::{
    coordinator_publication::encode_publication,
    directory::RouteTable,
    durable_coordinator::{Operation, Response},
    metadata_coordinator::CoordinatorState,
    migration::Request,
    runtime_durability::MetadataKv,
    types::*,
    wire,
};
use parking_lot::Mutex;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub trait Host: Send + Sync + 'static {
    fn members(&self) -> Result<Vec<u32>, Status>;
    fn can_migrate(&self, source:u32, destination:u32) -> Result<bool, Status>;
    fn tick(&self) {}
    /// Current authority, confirmed by a fresh durable-log read barrier.
    fn authority(&self) -> Result<u64, Status>;
    fn metadata(&self, authority: u64) -> Result<Box<dyn MetadataKv>, Status>;
    fn peer(&self, owner: u32, operation: u32, payload: &[u8]) -> Result<Vec<u8>, Status>;
}
/// Administrative observation only; encoding does not mark a reply delivered.
pub struct MigrationInspection {
    pub plan: Vec<u8>,
    pub phase: Option<Phase>,
    pub committed: Option<bool>,
}
struct Master {
    actor: CoordinatorState,
}
pub struct Manager {
    nodes: u32,
    tables: Vec<(Vec<u8>, u64, bool)>,
    initial: Vec<RouteTable>,
    identity: Vec<u8>,
    hello: Vec<u8>,
    host: Arc<dyn Host>,
    master: Option<Mutex<Master>>,
    migration: bool,
    migrations: Mutex<Option<std::sync::mpsc::Sender<u64>>>,
    stopping: AtomicBool,
    quiescing: AtomicBool,
    fenced: AtomicBool,
    authority: AtomicU64,
    thread: Mutex<Option<JoinHandle<()>>>,
}
impl Manager {
    pub fn start(
        nodes: u32,
        tables: Vec<(Vec<u8>, u64, bool)>,
        initial: Vec<RouteTable>,
        identity: Vec<u8>,
        hello: Vec<u8>,
        host: Arc<dyn Host>,
    ) -> Result<Arc<Self>, Status> {
        if nodes == 0 {
            return Err(Status::Invalid);
        }
        let master = if nodes > 1 {
            Some(Mutex::new(Master {
                actor: CoordinatorState::new(
                    (0..nodes).collect(),
                    copy_tables(&initial),
                    None,
                    false,
                    &[],
                )?,
            }))
        } else {
            None
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let manager = Arc::new(Self {
            nodes,
            tables,
            initial,
            identity,
            hello,
            host,
            master,
            migration: true,
            migrations: Mutex::new(Some(tx)),
            stopping: AtomicBool::new(false),
            quiescing: AtomicBool::new(false),
            fenced: AtomicBool::new(true),
            authority: AtomicU64::new(u64::MAX),
            thread: Mutex::new(None),
        });
        let running = manager.clone();
        let thread = thread::Builder::new()
            .name("cluster-manager".into())
            .spawn(move || {
                while !running.stopping.load(Ordering::Acquire) {
                    if let Ok(active) = running.refresh_authority() {
                        running.host.tick();
                        if let Some(generation) = active {
                            running.drive(generation);
                        }
                        if let Ok(generation) = rx.recv_timeout(Duration::from_millis(100)) {
                            running.drive(generation);
                        }
                    } else {
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .map_err(|_| Status::Io)?;
        *manager.thread.lock() = Some(thread);
        Ok(manager)
    }
    fn refresh_authority(&self) -> Result<Option<u64>, Status> {
        let term = self.host.authority()?;
        if self.authority.load(Ordering::Acquire) == term && !self.fenced.load(Ordering::Acquire) {
            return Ok(None);
        }
        self.fenced.store(true, Ordering::Release);
        let Some(master) = &self.master else {
            self.authority.store(term, Ordering::Release);
            self.fenced.store(false, Ordering::Release);
            return Ok(None);
        };
        let mut master = master.lock();
        master.actor = CoordinatorState::new(
            (0..self.nodes).collect(),
            copy_tables(&self.initial),
            None,
            false,
            &[],
        )?;
        master.actor = CoordinatorState::from_metadata(
            (0..self.nodes).collect(),
            copy_tables(&self.initial),
            &self.identity,
            self.host.metadata(term)?,
        )?;
        if self.host.authority()? != term {
            return Err(Status::Retry);
        }
        let active = master.actor.actor()?.active_plan().map(|p| p.generation);
        self.authority.store(term, Ordering::Release);
        self.fenced.store(false, Ordering::Release);
        Ok(active)
    }
    fn metadata_gate(&self) -> Result<(), Status> {
        if self.stopping.load(Ordering::Acquire)
            || self.fenced.load(Ordering::Acquire)
            || self.host.authority()? != self.authority.load(Ordering::Acquire)
        {
            return Err(Status::Retry);
        }
        Ok(())
    }
    fn fence_metadata(&self) {
        self.fenced.store(true, Ordering::Release);
    }
    fn execute_master(
        &self,
        master: &mut Master,
        operation: Operation,
    ) -> Result<Response, Status> {
        self.metadata_gate()?;
        let result = master.actor.execute(operation);
        if master.actor.failed() {
            self.fence_metadata();
        }
        result
    }
    fn request(&self, request: Request) -> Result<(), Status> {
        let mut master = self.master.as_ref().ok_or(Status::Invalid)?.lock();
        self.execute_master(&mut master, Operation::Request(request))
            .map(|_| ())
    }
    pub fn retirement_status(&self, owner:u32) -> Result<(bool,bool),Status> {
        self.metadata_gate()?;
        let master=self.master.as_ref().ok_or(Status::Invalid)?.lock();
        let actor=master.actor.actor()?;
        let bytes=encode_publication(actor)?;
        let snapshot=crate::routing_codec::decode(&bytes,&(0..self.nodes).collect::<Vec<_>>())?;
        let owns=snapshot.tables.iter().filter(|t|self.tables.iter().any(|(_,id,governed)|*id==t.table && *governed))
            .any(|t|t.boundaries.iter().any(|b|b.grant.owner==owner));
        Ok((owns,actor.active_plan().is_some()))
    }
    /// Return retained migration plans after a generation cursor, without
    /// changing protocol state or acknowledging delivery of any decision.
    pub fn inspect_migrations(&self, after: u64, limit: usize)
        -> Result<(Vec<MigrationInspection>, bool), Status>
    {
        if limit == 0 || limit > 1000 { return Err(Status::Invalid); }
        self.metadata_gate()?;
        let Some(master) = &self.master else { return Ok((Vec::new(), false)); };
        let master = master.lock();
        let actor = master.actor.actor()?;
        let mut result = Vec::new();
        for index in 0..actor.record_count() {
            let plan = actor.record_plan(index).ok_or(Status::Invalid)?;
            if plan.generation <= after { continue; }
            if result.len() == limit { return Ok((result, true)); }
            result.push(MigrationInspection {
                plan: wire::encode_plan(plan)?,
                phase: actor.active_plan().filter(|p| p.generation == plan.generation)
                    .and_then(|_| actor.current_phase()),
                // A decision is not a completed administrative operation until both
                // participants have acknowledged cleanup and the active plan clears.
                committed: if actor.active_plan().is_some_and(|p| p.generation == plan.generation) { None }
                    else { actor.outcome(plan.nonce).map(|o| o.committed) },
            });
        }
        Ok((result, false))
    }
    /// A stopped driver cannot continue migration or reconcile its durable state.
    pub fn worker_finished(&self) -> bool {
        self.thread.lock().as_ref().is_some_and(|thread| thread.is_finished())
    }
    pub fn ready(&self) -> bool {
        self.metadata_gate().is_ok()
    }
    pub fn handle(&self, operation: u32, payload: Vec<u8>) -> Result<Vec<u8>, Status> {
        self.metadata_gate()?;
        match operation {
            wire::HELLO if payload == self.hello => Ok(self.hello.clone()),
            wire::SNAPSHOT if payload.is_empty() => {
                if let Some(master) = &self.master {
                    encode_publication(master.lock().actor.actor()?)
                } else {
                    crate::routing_codec::encode(&crate::routing::Snapshot {
                        version: 0,
                        tables: copy_tables(&self.initial),
                    })
                }
            }
            wire::QUIESCE if payload.is_empty() => {
                self.quiescing.store(true, Ordering::Release);
                if let Some(master) = &self.master {
                    if master.lock().actor.actor()?.active_plan().is_some() {
                        return Err(Status::Retry);
                    }
                }
                Ok(Vec::new())
            }
            wire::ADMIN_BEGIN | wire::ADMIN_POLL | wire::ADMIN_ABORT => {
                self.admin(operation, payload)
            }
            _ => Err(Status::Invalid),
        }
    }
    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::Release);
        self.migrations.lock().take();
        if let Some(thread) = self.thread.lock().take() {
            let _ = thread.join();
        }
    }
    fn admin_result(
        &self,
        master: &mut Master,
        generation: u64,
        nonce: TxnId,
    ) -> Result<Vec<u8>, Status> {
        // Terminal replies still require both live cleanup/activation receipts.
        // On restart this is metadata inspection, not availability of those rows.
        let active = master
            .actor
            .actor()?
            .active_plan()
            .is_some_and(|p| p.generation == generation);
        let outcome = if active {
            None
        } else {
            match self.execute_master(master, Operation::Reply(nonce)) {
                Ok(Response::Replied(outcome)) => Some(outcome),
                Err(Status::Retry) => None,
                Err(error) => return Err(error),
                _ => return Err(Status::Invalid),
            }
        };
        wire::encode_outcome(generation, outcome)
    }
    fn admin(&self, operation: u32, payload: Vec<u8>) -> Result<Vec<u8>, Status> {
        let master = self.master.as_ref().ok_or(Status::Invalid)?;
        if operation == wire::ADMIN_BEGIN {
            if !self.migration {
                return Err(Status::Invalid);
            }
            let request = wire::decode_begin(&payload)?;
            let table = self
                .tables
                .iter()
                .find(|(name, _, _)| name == &request.table_name)
                .map(|(_, id, governed)| (*id, *governed));
            {
                let mut master = master.lock();
                if let Some(plan) = master.actor.actor()?.plan_for_nonce(request.nonce) {
                    if plan.source != request.source
                        || plan.destination != request.destination
                        || table != Some((plan.range.table, true))
                        || plan.range.lo != request.lo
                        || plan.range.hi != request.hi
                    {
                        return Err(Status::Invalid);
                    }
                    let generation = plan.generation;
                    return self.admin_result(&mut master, generation, request.nonce);
                }
                self.metadata_gate()?;
                if master.actor.actor()?.active_plan().is_some() {
                    return Err(Status::Busy);
                }
            }
            if !self.host.can_migrate(request.source,request.destination)? {return Err(Status::Invalid);}
            let (table, governed) = table.ok_or(Status::NotFound)?;
            if !governed {
                return Err(Status::Invalid);
            }
            // Every other fixed peer must have completed its real load and
            // agreed on the catalog and metadata mode. Recovery is not HELLO-ready.
            for owner in self.host.members()? {
                if self.host.peer(owner, wire::HELLO, &[])? != self.hello {
                    return Err(Status::Invalid);
                }
            }
            let mut master = master.lock();
            self.metadata_gate()?;
            if self.quiescing.load(Ordering::Acquire) {
                return Err(Status::Retry);
            }
            let generation = match self.execute_master(
                &mut master,
                Operation::Begin {
                    nonce: request.nonce,
                    source: request.source,
                    destination: request.destination,
                    range: KeyRange {
                        table,
                        lo: request.lo,
                        hi: request.hi,
                    },
                },
            )? {
                Response::Begun(generation) => generation,
                _ => return Err(Status::Invalid),
            };
            self.migrations
                .lock()
                .as_ref()
                .ok_or(Status::Retry)?
                .send(generation)
                .map_err(|_| Status::Retry)?;
            self.admin_result(&mut master, generation, request.nonce)
        } else {
            let nonce = wire::decode_nonce(&payload)?;
            let mut master = master.lock();
            let generation = master
                .actor
                .actor()?
                .plan_for_nonce(nonce)
                .ok_or(Status::NotFound)?
                .generation;
            if operation == wire::ADMIN_ABORT {
                self.metadata_gate()?;
                let actor = master.actor.actor()?;
                if actor
                    .active_plan()
                    .is_some_and(|p| p.generation == generation)
                    && !matches!(
                        actor.current_phase(),
                        Some(Phase::Committed | Phase::Aborted)
                    )
                {
                    self.execute_master(&mut master, Operation::Request(Request::Abort))?;
                }
            }
            self.admin_result(&mut master, generation, nonce)
        }
    }
    fn abort_requested(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
            || self.metadata_gate().is_err()
            || self.master.as_ref().is_some_and(|m| {
                m.lock().actor.actor().map_or(true, |actor| {
                    matches!(actor.current_phase(), Some(Phase::Aborted))
                })
            })
    }
    fn control(
        &self,
        generation: u64,
        owner: u32,
        command: Command,
        operation: u32,
        encoded: &[u8],
        expected: Option<Certificate>,
    ) -> Result<(), Status> {
        self.metadata_gate()?;
        if !self
            .master
            .as_ref()
            .ok_or(Status::Invalid)?
            .lock()
            .actor
            .actor()?
            .command_issued(generation, command)
        {
            return Err(Status::Invalid);
        }
        let reply = self.host.peer(owner, operation, encoded)?;
        let certificate = wire::decode_certificate(&reply, generation)?;
        if certificate != expected {
            return Err(Status::Invalid);
        }
        if let Some(certificate) = certificate {
            let mut master = self.master.as_ref().ok_or(Status::Invalid)?.lock();
            self.execute_master(
                &mut master,
                Operation::Receive {
                    generation,
                    owner,
                    certificate,
                },
            )?;
        }
        Ok(())
    }
    fn phase(&self, generation: u64) -> Result<Phase, Status> {
        self.metadata_gate()?;
        let master = self.master.as_ref().ok_or(Status::Invalid)?.lock();
        let actor = master.actor.actor()?;
        if !actor
            .active_plan()
            .is_some_and(|plan| plan.generation == generation)
        {
            return Err(Status::NotFound);
        }
        actor.current_phase().ok_or(Status::Invalid)
    }
    fn drive_before_commit(
        &self,
        generation: u64,
        source: u32,
        destination: u32,
        encoded: &[u8],
    ) -> Result<(), Status> {
        if self.abort_requested() {
            return Err(Status::Retry);
        }
        if matches!(self.phase(generation)?, Phase::Copy) {
            self.control(
                generation,
                destination,
                Command::Start,
                wire::command_operation(Command::Start),
                encoded,
                None,
            )?;
            match self.control(
                generation,
                destination,
                Command::Start,
                wire::PRECOPY,
                encoded,
                None,
            ) {
                Ok(()) | Err(Status::Retry | Status::Busy) => {}
                Err(error) => return Err(error),
            }
            if self.abort_requested() {
                return Err(Status::Retry);
            }
            self.request(Request::Freeze)?;
        }
        if matches!(self.phase(generation)?, Phase::Freezing) {
            self.control(
                generation,
                source,
                Command::Freeze,
                wire::command_operation(Command::Freeze),
                encoded,
                None,
            )?;
            loop {
                if self.abort_requested() {
                    return Err(Status::Retry);
                }
                match self.control(
                    generation,
                    source,
                    Command::Freeze,
                    wire::DRAIN,
                    encoded,
                    Some(Certificate::Drained),
                ) {
                    Ok(()) => break,
                    Err(Status::Busy | Status::Retry) => thread::sleep(Duration::from_millis(10)),
                    Err(error) => return Err(error),
                }
            }
            self.request(Request::Final)?;
        }
        if matches!(self.phase(generation)?, Phase::Final) {
            self.control(
                generation,
                destination,
                Command::Final,
                wire::command_operation(Command::Final),
                encoded,
                None,
            )?;
            loop {
                if self.abort_requested() {
                    return Err(Status::Retry);
                }
                match self.control(
                    generation,
                    destination,
                    Command::Final,
                    wire::FINAL_COPY,
                    encoded,
                    Some(Certificate::Ready),
                ) {
                    Ok(()) => break,
                    Err(Status::Busy | Status::Retry) => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => return Err(error),
                }
            }
            self.request(Request::Retire)?;
        }
        if matches!(self.phase(generation)?, Phase::Retiring) {
            loop {
                if self.abort_requested() {
                    return Err(Status::Retry);
                }
                match self.control(
                    generation,
                    source,
                    Command::Retire,
                    wire::command_operation(Command::Retire),
                    encoded,
                    Some(Certificate::Retired),
                ) {
                    Ok(()) => break,
                    Err(Status::Busy | Status::Retry) => thread::sleep(Duration::from_millis(10)),
                    Err(error) => return Err(error),
                }
            }
            self.request(Request::Commit)?;
            #[cfg(feature = "test-hooks")]
            crate::runtime_durability::test_pause("decision-committed");
        }
        self.metadata_gate()
    }
    fn drive(&self, generation: u64) {
        let Some(master) = &self.master else {
            return;
        };
        let prepared = (|| {
            let master = master.lock();
            let plan = master
                .actor
                .actor()?
                .plan(generation)
                .ok_or(Status::NotFound)?;
            Ok::<_, Status>((plan.source, plan.destination, wire::encode_plan(plan)?))
        })();
        let Ok((source, destination, encoded)) = prepared else {
            return;
        };
        let result = loop {
            let result = self.drive_before_commit(generation, source, destination, &encoded);
            if matches!(result, Err(Status::Retry | Status::Busy | Status::Io))
                && !self.abort_requested()
            {
                thread::sleep(Duration::from_millis(20));
                continue;
            }
            break result;
        };
        if let Err(error) = &result {
            eprintln!("Native sharding generation {generation} ({source} -> {destination}) failed before commit: {error:?}");
        }
        // An uncertain metadata append is never converted into an Abort.
        if self.metadata_gate().is_err() {
            return;
        }
        let command = {
            let mut master = master.lock();
            let Ok(actor) = master.actor.actor() else {
                return;
            };
            if matches!(actor.current_phase(), Some(Phase::Committed)) {
                Command::Commit
            } else {
                if result.is_err()
                    && !matches!(actor.current_phase(), Some(Phase::Aborted))
                    && self
                        .execute_master(&mut master, Operation::Request(Request::Abort))
                        .is_err()
                {
                    return;
                }
                Command::Abort
            }
        };
        // Both decisions are retained. Abort source first to invalidate frozen
        // capture, then destination; commit never rolls back after publication.
        for (owner, certificate) in [
            (source, Certificate::SourceDone),
            (destination, Certificate::DestinationDone),
        ] {
            while !self.stopping.load(Ordering::Acquire) && self.metadata_gate().is_ok() {
                if self
                    .control(
                        generation,
                        owner,
                        command,
                        wire::command_operation(command),
                        &encoded,
                        Some(certificate),
                    )
                    .is_ok()
                {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            if self.stopping.load(Ordering::Acquire) || self.metadata_gate().is_err() {
                return;
            }
        }
        // A completed admin reply includes routing publication at every data
        // shard. Transaction routing remains local between control changes.
        let publication = {
            let master = master.lock();
            match master.actor.actor().and_then(encode_publication) {
                Ok(bytes) => bytes,
                Err(_) => return,
            }
        };
        let Ok(members)=self.host.members() else {return;};
        for owner in members {
            while !self.stopping.load(Ordering::Acquire) && self.metadata_gate().is_ok() {
                if self.host.peer(owner, wire::PUBLISH, &publication).is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            if self.metadata_gate().is_err() {
                return;
            }
        }
        let _ = self.request(Request::Finish);
    }
}

fn copy_tables(tables: &[RouteTable]) -> Vec<RouteTable> {
    tables
        .iter()
        .map(|t| RouteTable {
            table: t.table,
            boundaries: t
                .boundaries
                .iter()
                .map(|b| Boundary {
                    start: b.start.clone(),
                    grant: b.grant,
                })
                .collect(),
        })
        .collect()
}
