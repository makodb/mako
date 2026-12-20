//! Loopback-only contract target. Closing the controller's stdin ends the run.
use mako_mongodb::document::Engine;
use mako_mongodb::server::{self, Config};
use mako_mongodb::storage::Store;
use std::io;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let config = Config {
        engine: Some(Engine::new(Store::in_memory()?)),
        ..Config::default()
    };
    let shutdown = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&shutdown);
    std::thread::spawn(move || {
        let _ = io::stdin().read_line(&mut String::new());
        signal.store(true, Ordering::Release);
    });
    println!("MAKO_MONGODB_LISTEN={}", listener.local_addr()?);
    server::serve(listener, config, shutdown)?;
    Ok(())
}
