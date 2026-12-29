use mako_runtime::node::{Config, RunningNode};
#[cfg(feature = "logging")]
use mako_runtime::process::promotion;
use std::{
    io::{BufRead, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}
fn main() {
    srpc::logging::Log::set_level(srpc::logging::Log::WARN);
    if let Err(error) = run() {
        eprintln!("mako_node: {error}");
        std::process::exit(1);
    }
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut config = None;
    #[cfg(feature = "s3-sim")]
    let mut simulation = None;
    #[cfg(feature = "s3-sim")]
    let mut journal_simulation = None;
    let mut exit_on_stdin = false;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--config" => config = Some(arguments.next().ok_or("--config requires a file")?),
            #[cfg(feature = "s3-sim")]
            "--s3-sim" | "--journal-s3-sim" => {
                let target = if argument == "--s3-sim" {
                    &mut simulation
                } else {
                    &mut journal_simulation
                };
                if target.is_some() {
                    return Err(format!("duplicate {argument}").into());
                }
                let spec = arguments
                    .next()
                    .ok_or_else(|| format!("{argument} requires PORT/BUCKET/PREFIX"))?;
                *target = Some(spec.parse::<sto_rocksdb::Simulator>()?);
            }
            "--exit-on-stdin-close" => exit_on_stdin = true,
            "--help" | "-h" => {
                #[cfg(feature = "s3-sim")]
                println!("Usage: mako_node --config FILE [--exit-on-stdin-close] [--s3-sim PORT/BUCKET/PREFIX] [--journal-s3-sim PORT/BUCKET/PREFIX]");
                #[cfg(not(feature = "s3-sim"))]
                println!("Usage: mako_node --config FILE [--exit-on-stdin-close]");
                return Ok(());
            }
            _ => return Err(format!("unknown argument: {argument}").into()),
        }
    }
    let path = config.ok_or("--config is required")?;
    let config: Config = mako_runtime::configuration::read(&path)?;
    #[cfg(feature = "logging")]
    let replica = config
        .replication
        .as_ref()
        .map(|r| (config.owner, r.group, r.id));
    #[cfg(feature = "logging")]
    if replica.is_some() {
        promotion::install()?;
    }
    // SAFETY: the signal callback only writes a lock-free atomic flag. Its
    // static address remains valid throughout this standalone process.
    unsafe {
        if libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t) == libc::SIG_ERR
            || libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t) == libc::SIG_ERR
        {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    let (closed, input) = mpsc::sync_channel(1);
    if exit_on_stdin {
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                match line {
                    Ok(line) if line.trim() != "stop" => (),
                    _ => break,
                }
            }
            let _ = closed.send(());
        });
    }
    #[cfg(feature = "s3-sim")]
    let mut node = RunningNode::start_simulated(config, simulation, journal_simulation)?;
    #[cfg(not(feature = "s3-sim"))]
    let mut node = RunningNode::start(config)?;
    println!("MAKO_LISTEN {}", node.address());
    std::io::stdout().flush()?;
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut announced = false;
    while !STOP.load(Ordering::Relaxed) {
        #[cfg(feature = "logging")]
        promotion::poll(|| {
            let next: Config = mako_runtime::configuration::read(&path)?;
            let r = next.replication.ok_or_else(promotion::changed_replica)?;
            if Some((next.owner, r.group, r.id)) != replica {
                return Err(promotion::changed_replica());
            }
            mako_runtime::node::Handle::from(&node).set_promotion_limits(r.promotion)
        });
        node.health()?;
        if !announced && node.ready() {
            println!("MAKO_READY {}", node.address());
            std::io::stdout().flush()?;
            announced = true;
        }
        if !announced && Instant::now() >= deadline {
            return Err("shard readiness deadline elapsed".into());
        }
        if exit_on_stdin {
            match input.recv_timeout(Duration::from_millis(50)) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        } else {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    node.shutdown();
    Ok(())
}
