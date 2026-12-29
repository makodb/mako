//! Send terminal output or session activity to the current primary.
//! Only Linux voters with a fixed loopback mapping share this local socket.
//! It accepts a new anonymous snapshot and a single $merge or $out stage
//! or a bounded session refresh, never a client command or arbitrary path.
use super::{
    out::{Destination, Target},
    Engine,
};
use crate::{
    catalog::Snapshot,
    error::{Error, Result},
    replica::Node,
    storage::{DocumentTransaction, Store, Worker},
};
use bson::{doc, Document};
use std::{
    io,
    net::{Shutdown, SocketAddr},
    os::unix::net::{UnixListener, UnixStream},
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[path = "relay_transport.rs"]
mod transport;

fn unavailable(_: io::Error) -> Error {
    Error::new(189, "PrimarySteppedDown", "No primary exists currently")
}

fn invalid() -> Error {
    Error::bad_value("invalid secondary output request")
}

pub(crate) struct Listener {
    socket: UnixListener,
    engine: Arc<Engine>,
    workers: Vec<(UnixStream, JoinHandle<()>)>,
}

impl Listener {
    pub(crate) fn bind(
        engine: Option<&Arc<Engine>>,
        address: SocketAddr,
    ) -> io::Result<Option<Self>> {
        let Some(engine) = engine.filter(|e| e.store.group().is_some()) else {
            return Ok(None);
        };
        let socket = UnixListener::bind_addr(&transport::address(address)?)?;
        socket.set_nonblocking(true)?;
        Ok(Some(Self {
            socket,
            engine: engine.clone(),
            workers: Vec::new(),
        }))
    }

    pub(crate) fn accept(&mut self) -> io::Result<()> {
        self.workers.retain(|(_, worker)| !worker.is_finished());
        let stream = match self.socket.accept() {
            Ok((stream, _)) => stream,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                return Ok(())
            }
            Err(e) => return Err(e),
        };
        if self.workers.len() >= 8 {
            return Ok(());
        }
        let control = stream.try_clone()?;
        let engine = self.engine.clone();
        let worker = thread::Builder::new()
            .name("mongo-output".into())
            .stack_size(crate::server::WORKER_STACK_BYTES)
            .spawn(move || {
                let _ = serve(&stream, &engine);
            })?;
        self.workers.push((control, worker));
        Ok(())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        for (stream, _) in &self.workers {
            let _ = stream.shutdown(Shutdown::Both);
        }
        for (_, worker) in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn serve(stream: &UnixStream, engine: &Engine) -> Result<()> {
    let store = &engine.store;
    let node = store.replica.get().ok_or_else(invalid)?;
    let _term = crate::replica::Scope::enter(node);
    node.check_writable_term()?;
    let mut worker = store.attach_worker()?;
    let key = store.read_transaction(&mut worker, |tx| tx.primary_output_key())?;
    transport::authenticate_secondary(stream, &key).map_err(unavailable)?;
    let request = transport::receive(stream)?;
    let mut connection = None;
    let _operation = crate::operation::Connection::begin_embedded(
        &mut connection,
        &doc! {"aggregate":1,"$db":"admin"},
        0,
    )?;
    crate::operation::observe_output_sender(stream).map_err(unavailable)?;
    let _scripts = crate::javascript::Scope::enter(engine.parameters.scripting);
    let result = (|| {
        node.check_writable_term()?;
        if request.get_i64("term") != Ok(node.log_term()) {
            return Err(unavailable(io::ErrorKind::NotConnected.into()));
        }
        if let Some(uses) = request.get("sessionUses") {
            let batch = uses
                .as_array()
                .filter(|rows| {
                    request.len() == 2
                        && (1..=crate::session_cache::RELAY_BATCH).contains(&rows.len())
                })
                .ok_or_else(invalid)?;
            // Only the primary assigns lastUse. Acknowledge the batch
            // after the parent TTL rows have committed through Raft.
            store.ensure_sessions_index(&mut worker, engine.parameters.sessions.timeout_minutes)?;
            store.transaction(&mut worker, |tx| {
                node.check_writable_term()?;
                let now = bson::DateTime::now();
                for record in batch {
                    let r = record
                        .as_document()
                        .filter(|d| d.len() == 2)
                        .ok_or_else(invalid)?;
                    let source = r.get("_id").ok_or_else(invalid)?;
                    let id = crate::session::Id::parse_at(source, "_id")?.parent();
                    if source.as_document() != Some(&id.to_document()) {
                        return Err(invalid());
                    }
                    let user = match r.get("user") {
                        Some(bson::Bson::Null) => None,
                        Some(bson::Bson::String(s)) => Some(s.as_str()),
                        _ => return Err(invalid()),
                    };
                    tx.refresh_session(&id, now, user)?;
                }
                Ok(())
            })?;
            return Ok(doc! {"ok":1.0});
        }
        if let Ok(nanos) = request.get_i64("budget") {
            let budget = Duration::from_nanos(u64::try_from(nanos).map_err(|_| invalid())?);
            crate::operation::set_deadline(Instant::now().checked_add(budget));
        }
        let snapshot = if request.contains_key("inspect") {
            None
        } else {
            let count = usize::try_from(request.get_i64("rows").map_err(|_| invalid())?)
                .map_err(|_| invalid())?;
            let file = transport::receive_file(stream).map_err(unavailable)?;
            Some(Snapshot::receive_output(file, count)?)
        };
        Target::receive(store, &mut worker, &request, snapshot)
    })();
    let reply = match result {
        Ok(reply) => reply,
        Err(error) => error.response(),
    };
    transport::send(stream, &reply)
}

pub(super) fn refresh_sessions(
    store: &Store,
    worker: &mut Worker,
    batch: Vec<Document>,
) -> Result<()> {
    let node = store.replica.get().ok_or_else(invalid)?;
    let _term = crate::replica::Scope::enter(node);
    let (endpoint, term) = node.output_primary()?;
    Prepared {
        endpoint,
        term,
        key: store.read_transaction(worker, |tx| tx.primary_output_key())?,
        request: doc! {"term":term, "sessionUses":batch},
    }
    .exchange(None)?;
    Ok(())
}

pub(super) struct Prepared {
    endpoint: SocketAddr,
    term: i64,
    key: ring::hmac::Key,
    request: Document,
}

impl Prepared {
    pub(super) fn new(
        node: &Node,
        tx: &mut DocumentTransaction<'_>,
        target: &Target,
        destination: &Destination,
        command: &Document,
    ) -> Result<Self> {
        let (endpoint, term) = node.output_primary()?;
        let mut request = target.forward(destination)?;
        if let Ok(concern) = command.get_document("writeConcern") {
            request.insert("writeConcern", concern.clone());
        }
        request.insert("term", term);
        let mut prepared = Self {
            endpoint,
            term,
            key: tx.primary_output_key()?,
            request,
        };
        // The secondary can have an older UUID after an earlier replacement.
        // Check the options and index definitions once, then pin the primary's
        // generation before evaluating the source. No socket stays open while
        // the pipeline runs.
        if let Some(shape) = target.replacement_shape(destination)? {
            prepared.request.insert("inspect", shape);
            let mut reply = prepared.exchange(None)?;
            prepared.request.remove("inspect");
            prepared.request.insert(
                "destination",
                reply.remove("destination").ok_or_else(invalid)?,
            );
        }
        Ok(prepared)
    }

    pub(super) fn submit(mut self, store: &Store, snapshot: Snapshot) -> Result<bson::Timestamp> {
        let node = store.replica.get().ok_or_else(invalid)?;
        if node.output_primary()? != (self.endpoint, self.term) {
            return Err(unavailable(io::ErrorKind::NotConnected.into()));
        }
        let (file, count) = snapshot.send_output()?;
        self.request
            .insert("rows", i64::try_from(count).map_err(|_| invalid())?);
        self.exchange(Some(file))?
            .get_timestamp("at")
            .map_err(|_| invalid())
    }

    fn exchange(&mut self, file: Option<std::fs::File>) -> Result<Document> {
        crate::operation::check_wait()?;
        let address = transport::address(self.endpoint).map_err(unavailable)?;
        let stream = UnixStream::connect_addr(&address).map_err(unavailable)?;
        transport::authenticate_primary(&stream, &self.key).map_err(unavailable)?;
        if let Some(duration) = crate::operation::remaining_time() {
            self.request.insert(
                "budget",
                i64::try_from(duration.as_nanos()).unwrap_or(i64::MAX),
            );
        }
        crate::operation::check_wait()?;
        transport::send(&stream, &self.request)?;
        if let Some(file) = file {
            transport::send_file(&stream, file).map_err(unavailable)?;
        }
        // Maintenance has no client deadline. Keep the socket's own
        // bounded read timeout so a paused peer cannot stop shutdown.
        if !self.request.contains_key("sessionUses") {
            transport::wait(&stream)?;
        }
        let reply = transport::receive(&stream)?;
        if reply.get_f64("ok") != Ok(1.0) {
            return Err(Error::from_primary(reply));
        }
        Ok(reply)
    }
}
