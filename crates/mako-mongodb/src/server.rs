use crate::{command, document, wire};
use std::io;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

// The owned BSON codec and response construction recurse through documents.
// Wire commands can contain 200 levels; stored documents have a separate limit.
// Reserve a fixed stack rather than depending on pthread stack-cache reuse.
const WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;

pub struct Config {
    pub max_connections: usize,
    /// Bounds blocked I/O within a frame, without expiring an idle connection.
    pub io_timeout: Duration,
    pub engine: Option<Arc<document::Engine>>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            // A single driver pool can open 100 sockets in parallel for a
            // chunked upload. Leave room for monitors and a second client.
            max_connections: 128,
            io_timeout: Duration::from_secs(60),
            engine: None,
        }
    }
}

/// Bounded connection ownership. Stopping the listener also closes live sockets
/// before joining workers, so partial input cannot hold shutdown indefinitely.
pub fn serve(listener: TcpListener, config: Config, shutdown: Arc<AtomicBool>) -> io::Result<()> {
    if config.max_connections == 0 || config.io_timeout.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid server limits",
        ));
    }
    listener.set_nonblocking(true)?;
    let next_connection = AtomicI64::new(1);
    let response_id = Arc::new(AtomicI32::new(1));
    let local = listener.local_addr()?;
    let host = std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| local.ip().to_string());
    let operations = crate::operation::Registry::listening(
        format!("{host}:{}", local.port()),
        Arc::clone(&shutdown),
        config.max_connections,
    );
    let mut maintenance: Vec<JoinHandle<()>> = Vec::new();
    if let Some(engine) = &config.engine {
        type Maintenance = fn(&document::Engine, &AtomicBool) -> crate::error::Result<()>;
        let tasks: [(&str, Maintenance); 3] = [
            ("mongo-cleanup", document::Engine::maintain),
            ("mongo-sessions", document::Engine::maintain_sessions),
            ("mongo-compact", document::Engine::maintain_compaction),
        ];
        for (name, run) in tasks {
            let background = Arc::clone(engine);
            let stopping = Arc::clone(&shutdown);
            let worker = thread::Builder::new()
                .name(name.into())
                .stack_size(WORKER_STACK_BYTES)
                .spawn(move || {
                    if let Err(error) = run(&background, &stopping) {
                        if error.code != 11600 || !stopping.load(Ordering::Acquire) {
                            eprintln!("MongoDB background maintenance: {error}");
                        }
                    }
                });
            match worker {
                Ok(worker) => maintenance.push(worker),
                Err(error) => {
                    shutdown.store(true, Ordering::Release);
                    engine.stop_backups();
                    for worker in maintenance {
                        let _ = worker.join();
                    }
                    engine.reset_backups();
                    return Err(error);
                }
            }
        }
    }
    let mut workers: Vec<(TcpStream, JoinHandle<()>)> = Vec::new();
    let result = (|| {
        while !shutdown.load(Ordering::Acquire) {
            workers.retain(|(_, worker)| !worker.is_finished());
            match listener.accept() {
                Ok((stream, peer)) => {
                    if workers.len() >= config.max_connections {
                        operations.metrics.rejected();
                        let _ = stream.shutdown(Shutdown::Both);
                        continue;
                    }
                    stream.set_nodelay(true)?;
                    stream.set_read_timeout(Some(config.io_timeout))?;
                    stream.set_write_timeout(Some(config.io_timeout))?;
                    let control = stream.try_clone()?;
                    let connection_id = next_connection.fetch_add(1, Ordering::Relaxed);
                    let operation_connection = operations
                        .connect(connection_id, Some(peer.to_string()))
                        .map_err(io::Error::other)?;
                    let responses = Arc::clone(&response_id);
                    let engine = config.engine.clone();
                    let worker = thread::Builder::new()
                        .name(format!("mongo-{connection_id}"))
                        .stack_size(WORKER_STACK_BYTES)
                        .spawn(move || {
                            if let Err(error) = connection(
                                stream,
                                connection_id,
                                &responses,
                                engine,
                                operation_connection,
                            ) {
                                if !matches!(
                                    error.kind(),
                                    io::ErrorKind::UnexpectedEof
                                        | io::ErrorKind::ConnectionReset
                                        | io::ErrorKind::BrokenPipe
                                        | io::ErrorKind::WouldBlock
                                        | io::ErrorKind::TimedOut
                                ) {
                                    eprintln!("MongoDB connection {connection_id}: {error}");
                                }
                            }
                        })?;
                    workers.push((control, worker));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) => return Err(error),
            }
        }
        Ok(())
    })();
    shutdown.store(true, Ordering::Release);
    operations.interrupt_all();
    if let Some(engine) = &config.engine {
        engine.stop_backups();
    }
    for (stream, _) in &workers {
        let _ = stream.shutdown(Shutdown::Both);
    }
    for (_, worker) in workers {
        let _ = worker.join();
    }
    for worker in maintenance {
        let _ = worker.join();
    }
    if let Some(engine) = &config.engine {
        engine.reset_backups();
    }
    result
}

fn connection(
    stream: TcpStream,
    connection_id: i64,
    responses: &AtomicI32,
    engine: Option<Arc<document::Engine>>,
    operations: crate::operation::Connection,
) -> io::Result<()> {
    let mut compression = crate::compression::Negotiation::default();
    let peer = stream.peer_addr()?;
    let local = stream.local_addr()?;
    let crate::tls::Accepted {
        mut stream,
        subject,
    } = crate::tls::accept(stream, engine.as_ref().map(|e| e.tls()))?;
    let mut context = engine
        .map(document::Context::new)
        .transpose()
        .map_err(io::Error::other)?;
    if let Some(context) = &mut context {
        context.authentication.socket(peer, local);
        context.authentication.certificate(subject);
    }
    while let Some((request, incoming)) = wire::read_metered(&mut stream)? {
        operations.metrics().incoming(incoming, request.compressor);
        let _operation = operations
            .begin(&request.command)
            .map_err(io::Error::other)?;
        let mut response = match (&request.command_error, &mut context) {
            (Some(error), _) => error.response(),
            (None, Some(context)) => context.execute_with_raw(
                &request.command,
                request.ordered_command.as_deref(),
                request.has_document_sequences,
                connection_id,
            ),
            (None, None) => command::execute_with_raw(
                &request.command,
                request.ordered_command.as_deref(),
                request.has_document_sequences,
                connection_id,
            ),
        };
        if operations.stopping() {
            return Ok(());
        }
        if response.get_f64("ok") == Ok(1.0)
            && matches!(
                request
                    .command
                    .keys()
                    .next()
                    .and_then(bson::FieldName::as_str),
                Some("hello" | "isMaster" | "ismaster")
            )
        {
            compression
                .accept(&request.command, &mut response)
                .map_err(io::Error::other)?;
            if let Ok(metadata) = request.command.get_document("client") {
                operations
                    .remember_client(metadata)
                    .map_err(io::Error::other)?;
            }
        }
        operations.completed(&request.command, &response);
        let outgoing = wire::write_metered(
            &mut stream,
            &request,
            responses.fetch_add(1, Ordering::Relaxed),
            &response,
        )?;
        std::io::Write::flush(&mut stream)?;
        operations.metrics().outgoing(outgoing, request.compressor);
    }
    Ok(())
}
