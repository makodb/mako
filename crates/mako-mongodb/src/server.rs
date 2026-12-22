use crate::{command, document, router::Endpoint, wire};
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
pub(crate) const WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;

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
    serve_with_router(listener, None, config, shutdown)
}

/// Run both endpoints on one engine. The connection budget, storage
/// maintenance, cancellation registry and shutdown are shared.
pub fn serve_with_router(
    listener: TcpListener,
    router: Option<TcpListener>,
    config: Config,
    shutdown: Arc<AtomicBool>,
) -> io::Result<()> {
    serve_with_routers(listener, router, None, config, shutdown)
}

/// Two distinct router addresses allow client-side selection and pinning.
/// Both route to one config server and share the connection budget.
pub fn serve_with_routers(
    listener: TcpListener,
    router: Option<TcpListener>,
    second_router: Option<TcpListener>,
    config: Config,
    shutdown: Arc<AtomicBool>,
) -> io::Result<()> {
    if config.max_connections == 0 || config.io_timeout.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid server limits",
        ));
    }
    listener.set_nonblocking(true)?;
    if let Some(second) = &second_router {
        let first = router.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "second router requires first router",
            )
        })?;
        let (a, b) = (first.local_addr()?, second.local_addr()?);
        let member = listener.local_addr()?;
        if !a.ip().is_loopback() || !b.ip().is_loopback() || a == b || a == member || b == member {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "routers require distinct private loopback addresses",
            ));
        }
    }
    for extra in router.iter().chain(&second_router) {
        if !config.engine.as_ref().is_some_and(|e| e.config_server()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "router requires a config server",
            ));
        }
        extra.set_nonblocking(true)?;
    }
    let next_connection = AtomicI64::new(1);
    let response_id = Arc::new(AtomicI32::new(1));
    let local = listener.local_addr()?;
    #[cfg(target_os = "linux")]
    let mut outputs = crate::document::relay::Listener::bind(config.engine.as_ref(), local)?;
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
    let engine = config.engine.as_deref();
    operations.logs.started(
        engine.and_then(document::Engine::log_options),
        engine.is_some_and(|e| e.authentication().enabled),
    )?;
    let mut maintenance: Vec<JoinHandle<()>> = Vec::new();
    if let Some(engine) = &config.engine {
        type Maintenance = fn(&document::Engine, &AtomicBool) -> crate::error::Result<()>;
        let tasks: [(&str, Maintenance); 4] = [
            ("mongo-cleanup", document::Engine::maintain),
            ("mongo-dbcheck", document::Engine::maintain_checks),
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
    let mut workers: Vec<(Arc<TcpStream>, JoinHandle<()>)> = Vec::new();
    let result = (|| {
        while !shutdown.load(Ordering::Acquire) {
            workers.retain(|(_, worker)| !worker.is_finished());
            #[cfg(target_os = "linux")]
            if let Some(listener) = &mut outputs {
                listener.accept()?;
            }
            let mut idle = true;
            for (listener, endpoint) in std::iter::once((&listener, Endpoint::Member))
                .chain(router.iter().map(|r| (r, Endpoint::FirstRouter)))
                .chain(second_router.iter().map(|r| (r, Endpoint::SecondRouter)))
            {
                match listener.accept() {
                    Ok((stream, peer)) => {
                        idle = false;
                        if workers.len() >= config.max_connections {
                            operations.metrics.rejected();
                            let _ = stream.shutdown(Shutdown::Both);
                            continue;
                        }
                        stream.set_nodelay(true)?;
                        stream.set_read_timeout(Some(config.io_timeout))?;
                        stream.set_write_timeout(Some(config.io_timeout))?;
                        let control = Arc::new(stream.try_clone()?);
                        let monitor = Arc::clone(&control);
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
                                    monitor,
                                    connection_id,
                                    &responses,
                                    engine,
                                    operation_connection,
                                    endpoint,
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
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                    Err(error) => return Err(error),
                }
            }
            if idle {
                thread::sleep(Duration::from_millis(5));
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
    #[cfg(target_os = "linux")]
    drop(outputs);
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
    control: Arc<TcpStream>,
    connection_id: i64,
    responses: &AtomicI32,
    engine: Option<Arc<document::Engine>>,
    operations: crate::operation::Connection,
    endpoint: Endpoint,
) -> io::Result<()> {
    let _endpoint = crate::router::Scope::enter(endpoint.routed());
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
        context.endpoint = endpoint;
        context.authentication.socket(peer, local);
        context.authentication.certificate(subject);
    }
    while let Some((mut request, incoming)) = wire::read_metered(&mut stream)? {
        operations.metrics().incoming(incoming, request.compressor);
        let exhaust = request.exhaust_allowed && !request.more_to_come;
        let mut following = false;
        // Each synthesized continuation has a new operation id and its own
        // deadline, cursor pin and authorization check. Only the first came
        // over the network. Never precompute or buffer a second batch.
        loop {
            let name = request
                .command
                .keys()
                .next()
                .and_then(bson::FieldName::as_str)
                .unwrap_or("");
            let handshake = matches!(name, "hello" | "isMaster" | "ismaster");
            // Defaults can make even an ordinary statement wait for peers.
            // Share the descriptor here. Only blocking paths poll it.
            let _operation = operations
                .begin_wire(&request.command, Some(Arc::clone(&control)), following)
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
            if operations.stopping() || context.as_ref().is_some_and(|ctx| ctx.close_without_reply)
            {
                return Ok(());
            }
            if handshake && response.get_f64("ok") == Ok(1.0) {
                finish_handshake(
                    &operations,
                    &mut compression,
                    name,
                    &request.command,
                    &mut response,
                    exhaust,
                )?;
            }
            operations.completed(&request.command, &response);
            if request.more_to_come
                && matches!(response.get_i32("code"), Ok(10107 | 13435 | 13436 | 189))
            {
                return Ok(());
            }
            let streaming = exhaust && response.get_f64("ok") == Ok(1.0);
            let cursor = if streaming && name == "getMore" {
                response
                    .get_document("cursor")
                    .ok()
                    .and_then(|c| c.get_i64("id").ok())
                    .filter(|id| *id != 0)
            } else {
                None
            };
            let more = streaming && handshake || cursor.is_some();
            let response_id = responses.fetch_add(1, Ordering::Relaxed);
            let sent = wire::write_metered(&mut stream, &request, response_id, &response, more)
                .and_then(|out| std::io::Write::flush(&mut stream).map(|()| out));
            if more && (!matches!(&sent, Ok((_, true))) || crate::operation::disconnected()) {
                if let (Some(id), Some(ctx)) = (cursor, context.as_mut()) {
                    ctx.discard_exhaust(id);
                }
                return Ok(());
            }
            let (outgoing, continuing) = sent?;
            operations.metrics().outgoing(outgoing, request.compressor);
            if !continuing {
                break;
            }
            request.id = response_id;
            following = true;
            if handshake {
                request.command.remove("speculativeAuthenticate");
                request.command.remove("saslSupportedMechs");
                request.command.remove("client");
                let version = response
                    .get_document("topologyVersion")
                    .map_err(io::Error::other)?
                    .clone();
                request.command.insert("topologyVersion", version);
                request.ordered_command = None;
            } else if let Some(id) = cursor {
                if request.command.get_i64("getMore") != Ok(id) {
                    request.command.insert("getMore", id);
                    request.ordered_command = None;
                }
            }
        }
    }
    Ok(())
}

fn finish_handshake(
    operations: &crate::operation::Connection,
    compression: &mut crate::compression::Negotiation,
    name: &str,
    command: &bson::Document,
    response: &mut bson::Document,
    exhaust: bool,
) -> io::Result<()> {
    if !response.contains_key("topologyVersion") {
        if let Err(error) =
            crate::replica::standalone_hello(operations.process(), command, name, response)
        {
            *response = error.response();
            return Ok(());
        }
    }
    if exhaust
        && matches!(
            command.get("maxAwaitTimeMS"),
            None | Some(bson::Bson::Null | bson::Bson::Undefined)
        )
    {
        *response = crate::error::Error::new(
            51756,
            "Location51756",
            "An isMaster or hello request with exhaust must specify 'maxAwaitTimeMS'",
        )
        .response();
        return Ok(());
    }
    compression
        .accept(command, response)
        .map_err(io::Error::other)?;
    if let Ok(metadata) = command.get_document("client") {
        operations
            .remember_client(metadata)
            .map_err(io::Error::other)?;
    }
    Ok(())
}
