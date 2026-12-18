use mako_mongodb::server::{self, Config};
use mako_mongodb::{document::Engine, storage::Store};
use std::net::TcpListener;
use std::sync::{atomic::AtomicBool, Arc};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut bind = "127.0.0.1:27017".to_owned();
    let mut dbpath = None;
    let mut config = Config::default();
    let mut sessions = mako_mongodb::session_options::Options::default();
    let mut args = std::env::args().skip(1);
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--bind" => bind = args.next().ok_or("--bind requires an address")?,
            "--dbpath" => dbpath = Some(args.next().ok_or("--dbpath requires a directory")?),
            "--maxConns" => {
                config.max_connections = args
                    .next()
                    .ok_or("--maxConns requires a value")?
                    .parse::<std::num::NonZeroUsize>()
                    .map_err(|_| "--maxConns requires a positive integer")?
                    .get();
            }
            "--setParameter" => {
                sessions.set_parameter(&args.next().ok_or("--setParameter requires name=value")?)?
            }
            "--help" => {
                println!("mako-mongodb --dbpath DIRECTORY [--bind 127.0.0.1:27017] [--maxConns COUNT] [--setParameter name=value]\nMongoDB 8.0 compatibility development server. See tests/mongodb/compatibility.json for gaps.");
                return Ok(());
            }
            _ => return Err(format!("unknown argument {argument}").into()),
        }
    }
    let store = Store::open(dbpath.ok_or("--dbpath is required")?)?;
    let listener = TcpListener::bind(bind)?;
    println!("MAKO_MONGODB_LISTEN={}", listener.local_addr()?);
    config.engine = Some(Engine::with_session_options(store, sessions));
    server::serve(listener, config, Arc::new(AtomicBool::new(false)))?;
    Ok(())
}
