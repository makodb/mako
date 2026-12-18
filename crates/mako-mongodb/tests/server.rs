use bson::{doc, Document};
use mako_mongodb::{command, document::Engine, server, storage::Store, wire};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

#[test]
fn capabilities_negotiate_compression_without_claiming_sessions_or_replication() {
    let reply = command::execute(
        &doc! { "hello": 1, "$db": "admin", "compression": ["zstd"] },
        7,
    );
    assert_eq!(reply.get_i32("maxWireVersion").unwrap(), 25);
    assert_eq!(reply.get_i64("connectionId").unwrap(), 7);
    assert!(!reply.contains_key("logicalSessionTimeoutMinutes"));
    assert!(!reply.contains_key("setName"));
    assert_eq!(
        reply.get_array("compression").unwrap(),
        &vec![bson::Bson::String("zstd".into())]
    );
    assert_eq!(
        command::execute(&doc! { "madeUp": 1, "$db": "test" }, 1)
            .get_i32("code")
            .unwrap(),
        59
    );
}

#[test]
fn unknown_options_and_invalid_api_versions_are_errors() {
    for command in [
        doc! { "ping": 1, "$db": "admin", "unexpected": 1 },
        doc! { "ping": 1, "$db": "admin", "apiVersion": "2" },
        doc! { "ping": 1, "$db": "admin", "apiStrict": true },
        doc! { "ping": 1, "$db": "admin", "apiVersion": "1", "apiStrict": "yes" },
        doc! { "ping": 1 },
    ] {
        assert_eq!(command::execute(&command, 1).get_f64("ok").unwrap(), 0.0);
    }
}

#[test]
fn tcp_endpoint_handles_requests_and_shutdown_interrupts_partial_input() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = shutdown.clone();
    let directory = tempfile::tempdir().unwrap();
    let config = server::Config {
        max_connections: 1,
        engine: Some(Engine::new(Store::open(directory.path()).unwrap())),
        ..Default::default()
    };
    let thread = std::thread::spawn(move || server::serve(listener, config, stop).unwrap());
    let mut stream = TcpStream::connect(address).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let command = bson::to_vec(&doc! { "ping": 1, "$db": "admin" }).unwrap();
    let mut frame = Vec::new();
    for integer in [(21 + command.len()) as i32, 15, 0, wire::OP_MSG, 0] {
        frame.extend(integer.to_le_bytes());
    }
    frame.push(0);
    frame.extend(command);
    stream.write_all(&frame).unwrap();
    let mut header = [0; 16];
    stream.read_exact(&mut header).unwrap();
    assert_eq!(i32::from_le_bytes(header[8..12].try_into().unwrap()), 15);
    let length = i32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
    let mut payload = vec![0; length - 16];
    stream.read_exact(&mut payload).unwrap();
    assert_eq!(
        Document::from_reader(&mut &payload[5..])
            .unwrap()
            .get_f64("ok")
            .unwrap(),
        1.0
    );
    // The first socket is active. The listener must reject a second
    // connection even while the first is idle between commands.
    let mut excess = TcpStream::connect(address).unwrap();
    excess
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    assert!(matches!(excess.read(&mut [0; 1]), Ok(0)));
    stream.write_all(&[24, 0]).unwrap();
    shutdown.store(true, Ordering::Release);
    thread.join().unwrap();
}

#[test]
fn idle_connections_survive_io_timeouts_but_partial_frames_expire() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = shutdown.clone();
    let config = server::Config {
        io_timeout: Duration::from_millis(40),
        ..Default::default()
    };
    let thread = std::thread::spawn(move || server::serve(listener, config, stop).unwrap());
    let connect = || {
        let stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
    };
    let ping = |stream: &mut TcpStream| {
        let command = bson::to_vec(&doc! {"ping": 1, "$db": "admin"}).unwrap();
        let mut frame = Vec::new();
        for integer in [(21 + command.len()) as i32, 91, 0, wire::OP_MSG, 0] {
            frame.extend(integer.to_le_bytes());
        }
        frame.push(0);
        frame.extend(command);
        stream.write_all(&frame).unwrap();
        let mut header = [0; 16];
        stream.read_exact(&mut header).unwrap();
        assert_eq!(i32::from_le_bytes(header[8..12].try_into().unwrap()), 91);
        let length = i32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        let mut body = vec![0; length - 16];
        stream.read_exact(&mut body).unwrap();
        assert_eq!(
            Document::from_reader(&mut &body[5..])
                .unwrap()
                .get_f64("ok")
                .unwrap(),
            1.0
        );
    };
    let mut established = connect();
    ping(&mut established);
    let mut fresh = connect();
    let mut partial = connect();
    partial.write_all(&[24, 0]).unwrap();
    std::thread::sleep(Duration::from_millis(160));
    ping(&mut established);
    ping(&mut fresh);
    assert_eq!(partial.read(&mut [0; 1]).unwrap(), 0);
    // Shutdown also releases workers waiting between frames.
    shutdown.store(true, Ordering::Release);
    thread.join().unwrap();
    assert_eq!(established.read(&mut [0; 1]).unwrap(), 0);
    assert_eq!(fresh.read(&mut [0; 1]).unwrap(), 0);
}
