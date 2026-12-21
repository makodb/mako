use mako_mongodb::document::Engine;
use mako_mongodb::server::{self, Config};
use std::net::TcpListener;
use std::sync::{atomic::AtomicBool, Arc};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let Some(startup) = mako_mongodb::startup::Startup::parse(std::env::args().collect())? else {
        println!("mako-mongodb --dbpath DIRECTORY [--bind 127.0.0.1:27017] [--maxConns COUNT] [--replSet NAME [--makoRouter 127.0.0.1:27018 [--makoSecondRouter 127.0.0.1:27019] [--makoShard SET/localhost:PORT] | --shardsvr [--makoConfig SET/localhost:PORT]]]\n  [--makoRaftPeers CLIENT@RAFT,CLIENT@RAFT,... [--makoRaftBootstrap GROUP_ID]]\n  [--oplogSize MB] [--oplogMinRetentionHours HOURS] [--auth | --noauth] [--noscripting] [--setParameter name=value]\n  [--logpath FILE [--logappend] [--logRotate rename|reopen]]\n  [--tlsMode disabled|allowTLS|preferTLS|requireTLS --tlsCertificateKeyFile PEM --tlsCAFile PEM\n   [--tlsCRLFile PEM] [--tlsDisabledProtocols LIST] [--tlsAllowConnectionsWithoutCertificates]]\nMongoDB 8.0 compatibility development server. See tests/mongodb/compatibility.json for gaps.");
        return Ok(());
    };
    let listener = TcpListener::bind(&startup.bind)?;
    let router = startup.router.map(TcpListener::bind).transpose()?;
    let second = startup.second_router.map(TcpListener::bind).transpose()?;
    let store = startup.open_store()?;
    let mut config = Config::default();
    if let Some(limit) = startup.max_connections {
        config.max_connections = limit.get();
    }
    let address = listener.local_addr()?;
    config.engine = Some(Engine::for_listener(store, startup, address)?);
    if let Some(listener) = &router {
        println!("MAKO_MONGODB_ROUTER={}", listener.local_addr()?);
    }
    if let Some(listener) = &second {
        println!("MAKO_MONGODB_SECOND_ROUTER={}", listener.local_addr()?);
    }
    println!("MAKO_MONGODB_LISTEN={address}");
    server::serve_with_routers(
        listener,
        router,
        second,
        config,
        Arc::new(AtomicBool::new(false)),
    )?;
    Ok(())
}
