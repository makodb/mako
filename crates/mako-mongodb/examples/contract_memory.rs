//! Loopback-only contract target. Closing the controller's stdin ends the run.
use mako_mongodb::document::Engine;
use mako_mongodb::server::{self, Config};
use mako_mongodb::startup::Startup;
use mako_mongodb::storage::Store;
use std::io;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<_> = std::env::args().collect();
    let fixed = args.iter().any(|a| a == "--bind");
    args.extend(["--dbpath".into(), ":memory:".into()]);
    let startup = Startup::parse(args)?.ok_or("expected server arguments")?;
    let address: std::net::SocketAddr =
        if fixed { &startup.bind } else { "127.0.0.1:0" }.parse()?;
    if !address.ip().is_loopback() {
        return Err("contract endpoint must use loopback".into());
    }
    let listener = TcpListener::bind(address)?;
    let router = startup.router.map(TcpListener::bind).transpose()?;
    let second = startup.second_router.map(TcpListener::bind).transpose()?;
    let store = if router.is_some() {
        Store::in_memory_config()?
    } else {
        Store::in_memory()?
    };
    let config = Config {
        engine: Some(Engine::for_listener(
            store,
            startup,
            listener.local_addr()?,
        )?),
        ..Config::default()
    };
    let shutdown = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&shutdown);
    std::thread::spawn(move || {
        let _ = io::stdin().read_line(&mut String::new());
        signal.store(true, Ordering::Release);
    });
    if let Some(listener) = &router {
        println!("MAKO_MONGODB_ROUTER={}", listener.local_addr()?);
    }
    if let Some(listener) = &second {
        println!("MAKO_MONGODB_SECOND_ROUTER={}", listener.local_addr()?);
    }
    println!("MAKO_MONGODB_LISTEN={}", listener.local_addr()?);
    server::serve_with_routers(listener, router, second, config, shutdown)?;
    Ok(())
}
