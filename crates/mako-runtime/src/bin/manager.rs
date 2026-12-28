use mako_runtime::manager::{Config, RunningManager};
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
        eprintln!("mako_manager: {error}");
        std::process::exit(1);
    }
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut config = None;
    let mut exit_on_stdin = false;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--config" => config = Some(arguments.next().ok_or("--config requires a file")?),
            "--exit-on-stdin-close" => exit_on_stdin = true,
            "--help" | "-h" => {
                println!("Usage: mako_manager --config FILE [--exit-on-stdin-close]");
                return Ok(());
            }
            _ => return Err(format!("unknown argument: {argument}").into()),
        }
    }
    let path = config.ok_or("--config is required")?;
    let config: Config = mako_runtime::configuration::read(&path)?;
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
    let replicated = config.replication.is_some();
    let replica = config.replication.as_ref().map(|r| (r.group, r.id));
    if replicated {
        promotion::install()?;
    }
    let mut node = RunningManager::start(config)?;
    println!("MAKO_MANAGER_LISTEN {}", node.address());
    std::io::stdout().flush()?;
    let deadline = Instant::now() + Duration::from_secs(300);
    let mut announced = false;
    while !STOP.load(Ordering::Relaxed) {
        promotion::poll(|| {
            let next: Config = mako_runtime::configuration::read(&path)?;
            let r = next.replication.ok_or_else(promotion::changed_replica)?;
            if Some((r.group, r.id)) != replica {
                return Err(promotion::changed_replica());
            }
            node.set_promotion_limits(r.promotion)
        });
        if let Some(failure) = node.failure() {
            return Err(failure.into());
        }
        if !announced && node.ready() {
            println!("MAKO_MANAGER_READY {}", node.address());
            std::io::stdout().flush()?;
            announced = true;
        }
        // A healthy follower may remain on standby indefinitely. Listening
        // signals process startup; READY signals authoritative leader service.
        if !replicated && !announced && Instant::now() >= deadline {
            return Err("manager readiness deadline elapsed".into());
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
