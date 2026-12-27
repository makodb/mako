//! Private durable coordinator. The controller releases barriers over
//! inherited pipes, with no control protocol on the database listeners.
use mako_mongodb::document::Engine;
use mako_mongodb::server::{self, Config};
use mako_mongodb::startup::Startup;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::{atomic::AtomicBool, Arc};

fn barrier(phase: &'static str) {
    let mut input = [0u8];
    if writeln!(io::stdout(), "MAKO_COMMIT_BOUNDARY={phase}").is_err()
        || io::stdout().flush().is_err()
        || io::stdin().read_exact(&mut input).is_err()
        || input[0] != b'+'
    {
        // A disconnected controller can never release a decision.
        std::process::exit(2);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut startup =
        Startup::parse(std::env::args().collect())?.ok_or("expected server arguments")?;
    let address: SocketAddr = startup.bind.parse()?;
    let router = startup.router.ok_or("expected a private router")?;
    if !address.ip().is_loopback() || !router.ip().is_loopback() || startup.second_router.is_some()
    {
        return Err("expected two private loopback listeners".into());
    }
    startup.install_commit_probe(barrier)?;
    let member = TcpListener::bind(address)?;
    let listener = TcpListener::bind(router)?;
    let store = startup.open_store()?;
    let config = Config {
        engine: Some(Engine::for_listener(store, startup, member.local_addr()?)?),
        ..Config::default()
    };
    println!("MAKO_MONGODB_ROUTER={}", listener.local_addr()?);
    println!("MAKO_MONGODB_LISTEN={}", member.local_addr()?);
    server::serve_with_router(
        member,
        Some(listener),
        config,
        Arc::new(AtomicBool::new(false)),
    )?;
    Ok(())
}
