//! Manager administration. CLI parsing, formatting and retry tests need no storage engine.
mod args;
mod connection;
mod execute;
mod legacy;
mod output;
mod profiles;
mod shell;
#[cfg(test)]
mod tests;
use args::{Checkpoint, Cli, Command, Format, History, Migration, Replica, Request, Shard};
use clap::{CommandFactory, Parser};
use serde_json::Value;
use std::{
    io::{self, IsTerminal, Write},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use sto_core::protocol::contracts::Transport;

#[derive(Debug, Clone)]
pub struct Failure {
    pub exit: i32,
    pub kind: String,
    pub message: String,
    pub data: Option<Value>,
}
impl Failure {
    fn new(exit: i32, kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            exit,
            kind: kind.into(),
            message: message.into(),
            data: None,
        }
    }
    fn usage(message: impl Into<String>) -> Self {
        Self::new(2, "usage", message)
    }
    fn unknown(message: impl Into<String>) -> Self {
        Self::new(
            5,
            "uncertain",
            format!(
                "{}; retain and replay the exact request, or inspect its request ID",
                message.into()
            ),
        )
    }
    fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
    fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }
}
impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::new(1, "io", e.to_string())
    }
}
impl From<crate::wire::Error> for Failure {
    fn from(e: crate::wire::Error) -> Self {
        use crate::wire::ErrorCode::*;
        let exit = match e.code {
            Transport | Closed => 3,
            Unknown | CommittedFailure => 5,
            _ => 4,
        };
        Self::new(exit, format!("{:?}", e.code).to_lowercase(), e.to_string())
    }
}
static INTERRUPTED: AtomicBool = AtomicBool::new(false);
fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::Relaxed)
}
extern "C" fn interrupt(_: libc::c_int) {
    INTERRUPTED.store(true, Ordering::Relaxed);
}
fn signals() {
    unsafe {
        libc::signal(libc::SIGINT, interrupt as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, interrupt as *const () as libc::sighandler_t);
    }
}
fn validate(cli: &Cli, command: &Command) -> Result<(), Failure> {
    let mutation = matches!(
        command,
        Command::Shard(
            Shard::Add { .. } | Shard::Activate { .. } | Shard::Drain { .. } | Shard::Remove { .. }
        ) | Command::Replica(
            Replica::AddLearner { .. }
                | Replica::Promote { .. }
                | Replica::Withdraw { .. }
                | Replica::Remove { .. }
        ) | Command::Migration(Migration::Begin { .. } | Migration::Abort { .. })
            | Command::Request(Request::Apply { .. })
    );
    if cli.watch_ms.is_some() && (!command.read_only() || cli.wait) {
        return Err(Failure::usage(
            "watch requires a read-only command without --wait",
        ));
    }
    if (cli.dry_run || cli.request_out.is_some()) && !mutation {
        return Err(Failure::usage("--dry-run and --request-out require a shard, replica or migration mutation, or request apply"));
    }
    if cli.wait
        && !(mutation
            || matches!(
                command,
                Command::Request(Request::Wait { .. } | Request::Show { .. })
                    | Command::Migration(Migration::Status { .. })
            ))
    {
        return Err(Failure::usage(
            "--wait requires a durable request or migration",
        ));
    }
    if cli.wait && cli.dry_run {
        return Err(Failure::usage("--wait conflicts with --dry-run"));
    }
    Ok(())
}
fn sleep(duration: Duration) -> bool {
    let until = Instant::now() + duration;
    while Instant::now() < until {
        if interrupted() {
            return false;
        }
        std::thread::sleep(
            until
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(50)),
        );
    }
    true
}
fn once(
    cli: &Cli,
    command: &Command,
    transport: &dyn Transport,
) -> (Result<Value, Failure>, Format) {
    let format = cli.format.unwrap_or_default();
    if let Err(e) = validate(cli, command) {
        return (Err(e), format);
    }
    if let Some(result) = execute::local(cli, command) {
        return (result, format);
    }
    let profile = if matches!(
        command,
        Command::Checkpoint(Checkpoint::Shard {
            address: Some(_),
            ..
        }) | Command::History(
            History::Set {
                address: Some(_),
                ..
            } | History::Status {
                address: Some(_),
                ..
            }
        )
    ) && cli.cluster.is_none()
        && cli.context.is_none()
        && cli.endpoints.is_empty()
    {
        Ok(profiles::Profile {
            cluster: "direct-shard".into(),
            endpoints: vec![],
            timeout_ms: cli.timeout_ms.unwrap_or(10_000),
            format,
        })
    } else {
        profiles::resolve(cli)
    };
    match profile {
        Ok(profile) => {
            let client = connection::Client::new(&profile, transport);
            (execute::run(&client, cli, command), profile.format)
        }
        Err(e) => (Err(e), format),
    }
}
fn dispatch(
    cli: &Cli,
    transport: &dyn Transport,
    writer: &mut dyn Write,
    legacy: legacy::Style,
) -> i32 {
    let Some(command) = &cli.action else {
        return 2;
    };
    if let Command::Completion { shell } = command {
        clap_complete::generate(*shell, &mut Cli::command(), "mako_admin", writer);
        return 0;
    }
    let mut count = 0;
    let mut exit = 0;
    loop {
        let start = Instant::now();
        let (result, format) = once(cli, command, transport);
        let elapsed = start.elapsed().as_millis();
        let code = result.as_ref().err().map_or(0, |e| e.exit);
        if let Err(e) = &result {
            eprintln!("mako_admin: {}", e.message);
        }
        if code != 0 {
            exit = code;
        }
        let rendered = if legacy != legacy::Style::None {
            legacy::render(writer, legacy, &result)
        } else {
            output::render(
                writer,
                format,
                &output::envelope(command.name(), &result, elapsed),
            )
        };
        if let Err(e) = rendered.and_then(|_| writer.flush()) {
            eprintln!("mako_admin: {e}");
            return 1;
        }
        if cli.timing {
            eprintln!("{}: {elapsed} ms", command.name());
        }
        count += 1;
        let Some(interval) = cli.watch_ms else {
            return exit;
        };
        if code == 2 || cli.count.is_some_and(|n| count >= n) {
            return exit;
        }
        if !sleep(Duration::from_millis(interval)) {
            return 130;
        }
    }
}
/// Process entry point. All user-visible diagnostics and exit statuses are owned here.
pub fn run() -> i32 {
    signals();
    let (argv, legacy) = legacy::normalize(std::env::args().collect());
    let cli = match Cli::try_parse_from(argv) {
        Ok(cli) => cli,
        Err(e) => {
            let code = e.exit_code();
            let _ = e.print();
            return code;
        }
    };
    if cli.action.is_some() && (!cli.commands.is_empty() || cli.file.is_some()) {
        eprintln!("mako_admin: use a command, -c, or -f, not more than one");
        return 2;
    }
    let mut writer: Box<dyn Write> = match &cli.output {
        Some(path) => match output::create_file(path) {
            Ok(f) => Box::new(f),
            Err(e) => {
                eprintln!("mako_admin: {e}");
                return 1;
            }
        },
        None => Box::new(io::stdout()),
    };
    let transport = connection::Network::default();
    if cli.action.is_none() || matches!(cli.action, Some(Command::Shell)) {
        if cli.watch_ms.is_some() || cli.dry_run || cli.wait || cli.request_out.is_some() {
            eprintln!(
                "mako_admin: mutation/watch flags belong to individual script or shell commands"
            );
            return 2;
        }
        shell::run(cli, &transport, &mut writer, io::stdin().is_terminal())
    } else {
        dispatch(&cli, &transport, &mut writer, legacy)
    }
}
