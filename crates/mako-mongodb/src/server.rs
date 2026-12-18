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
    let operations = crate::operation::Registry::new(format!("{host}:{}", local.port()));
    let mut maintenance: Vec<JoinHandle<()>> = Vec::new();
    if let Some(engine) = &config.engine {
        for sessions in [false, true] {
            let engine = Arc::clone(engine);
            let stopping = Arc::clone(&shutdown);
            let worker = thread::Builder::new()
                .name(
                    if sessions {
                        "mongo-sessions"
                    } else {
                        "mongo-cleanup"
                    }
                    .into(),
                )
                .stack_size(WORKER_STACK_BYTES)
                .spawn(move || {
                    let result = if sessions {
                        engine.maintain_sessions(&stopping)
                    } else {
                        engine.maintain(&stopping)
                    };
                    if let Err(error) = result {
                        eprintln!("MongoDB background maintenance: {error}");
                    }
                });
            match worker {
                Ok(worker) => maintenance.push(worker),
                Err(error) => {
                    shutdown.store(true, Ordering::Release);
                    for worker in maintenance {
                        let _ = worker.join();
                    }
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
    for (stream, _) in &workers {
        let _ = stream.shutdown(Shutdown::Both);
    }
    for (_, worker) in workers {
        let _ = worker.join();
    }
    for worker in maintenance {
        let _ = worker.join();
    }
    result
}

fn connection(
    mut stream: TcpStream,
    connection_id: i64,
    responses: &AtomicI32,
    engine: Option<Arc<document::Engine>>,
    operations: crate::operation::Connection,
) -> io::Result<()> {
    let mut compression = crate::compression::Negotiation::default();
    let mut context = engine
        .map(document::Context::new)
        .transpose()
        .map_err(io::Error::other)?;
    while let Some(request) = wire::read_request(&mut stream)? {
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
        wire::write_response(
            &mut stream,
            &request,
            responses.fetch_add(1, Ordering::Relaxed),
            &response,
        )?;
    }
    Ok(())
}
